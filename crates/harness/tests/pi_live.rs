#![cfg(unix)]
use futures::StreamExt;
use std::{os::unix::fs::PermissionsExt, time::Duration};
use tokio::sync::{mpsc, oneshot};
use zeron_harness::{CancellationToken, Harness, PiHarness, RunControls, SteerMessage};
use zeron_proto::{AgentEvent, DoneStatus, RunRequest, SandboxLevel, UserInputAnswer};

fn isolated_pi() -> (tempfile::TempDir, PiHarness) {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let agent = cwd.join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        r#"{"retry":{"enabled":false}}"#,
    )
    .unwrap();
    let extensions = agent.join("extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(
        extensions.join("probe.ts"),
        include_str!("fixtures/pi-rpc-probe.ts"),
    )
    .unwrap();
    let exe = PiHarness::new()
        .resolve_executable()
        .expect("Pi CLI installed");
    let quote =
        |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    let wrapper = cwd.join("pi-probe");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexport PI_CODING_AGENT_DIR={}\nexec {} \"$@\"\n",
            quote(&agent),
            quote(&exe)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let harness = PiHarness::new()
        .with_executable(wrapper)
        .with_agent_dir(&agent)
        .with_session_store(cwd.join("index"));
    (dir, harness)
}

#[tokio::test]
#[ignore = "requires Pi >= 0.85.1 installed; uses only a local mock provider"]
async fn real_pi_mock_lifecycle() {
    let (dir, harness) = isolated_pi();
    let cwd = dir.path();
    let mut session = None;
    for (prompt, expected) in [
        ("/probe-noop", DoneStatus::Completed),
        ("hello", DoneStatus::Completed),
        ("/probe-new", DoneStatus::Completed),
        ("resume", DoneStatus::Completed),
        ("/probe-noop", DoneStatus::Completed),
        ("/probe-input", DoneStatus::Completed),
        ("error", DoneStatus::Errored),
        ("slow", DoneStatus::Interrupted),
        ("steering slow", DoneStatus::Completed),
        ("/probe-new", DoneStatus::Completed),
        ("/probe-metadata", DoneStatus::Completed),
    ] {
        let (steer, steering) = mpsc::channel(8);
        let interrupt = CancellationToken::new();
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            steering,
            interrupt: interrupt.clone(),
            request_input: Box::new(|questions| {
                let (tx, rx) = oneshot::channel();
                tx.send(vec![UserInputAnswer {
                    question_id: questions[0].id.clone(),
                    labels: vec!["local answer".into()],
                }])
                .unwrap();
                rx
            }),
            turn: Default::default(),
        };
        let request = RunRequest {
            prompt: prompt.into(),
            harness: None,
            model: Some("zeron-probe/mock".into()),
            reasoning: None,
            model_options: Default::default(),
            cwd: cwd.display().to_string(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            access: Default::default(),
            plan: false,
            code_mode: false,
            zeron_mcp_only: false,
            resume: session.clone(),
            attachments: vec![],
            worktree: None,
            mcp: None,
            env: Default::default(),
            extra_mcp: Vec::new(),
            system_instructions: None,
            disable_native_subagents: false,
        };
        let previous_session = session.clone();
        let mut stream = harness.run(request, controls).await.unwrap();
        let mut sender = Some(steer);
        let mut done = 0;
        let mut confirmed = 0;
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(event) = stream.next().await {
                match event.unwrap() {
                    AgentEvent::SessionStarted { session_id, .. } => {
                        if let Some(old) = &session {
                            if prompt != "/probe-new" {
                                assert_eq!(old, &session_id);
                            }
                        }
                        session = Some(session_id);
                        if prompt == "steering slow" {
                            sender
                                .take()
                                .unwrap()
                                .send(SteerMessage {
                                    prompt: "redirect".into(),
                                    message_id: None,
                                    attachments: Vec::new(),
                                    config: None,
                                })
                                .await
                                .unwrap();
                        } else {
                            sender.take();
                        }
                        if prompt == "slow" {
                            let token = interrupt.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(150)).await;
                                token.cancel();
                            });
                        }
                    }
                    AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                    AgentEvent::Steered { .. } => confirmed += 1,
                    AgentEvent::Done {
                        status,
                        error,
                        session_id,
                        ..
                    } => {
                        assert_eq!(
                            session_id, session,
                            "Done must publish the current native session identity"
                        );
                        assert_eq!(status, expected, "{prompt}: {error:?}");
                        done += 1;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("native Pi run must settle");
        assert_eq!(done, 1, "{prompt}: {text}");
        if prompt == "/probe-new" {
            assert_ne!(session, previous_session);
        }
        if prompt == "/probe-input" {
            assert!(text.contains("answer:local answer"), "{text}");
        }
        if prompt == "steering slow" {
            assert_eq!(confirmed, 1);
            assert!(text.contains("MOCK:redirect"), "{text}");
        }
        if matches!(prompt, "hello" | "resume") {
            assert_eq!(text, format!("MOCK:{prompt}"));
        }
    }
    let (_, steering) = mpsc::channel(1);
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        steering,
        interrupt: CancellationToken::new(),
        request_input: Box::new(|_| oneshot::channel().1),
        turn: Default::default(),
    };
    let request = RunRequest {
        prompt: "after loss".into(),
        harness: None,
        model: Some("zeron-probe/mock".into()),
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        resume: session.clone(),
        attachments: vec![],
        worktree: None,
        mcp: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    };
    let events: Vec<_> = tokio::time::timeout(
        Duration::from_secs(20),
        harness
            .run(request, controls)
            .await
            .unwrap()
            .map(Result::unwrap)
            .collect(),
    )
    .await
    .expect("native Pi run must settle");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Error { message }
            if message.contains("without the previous context"))),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Done { status, session_id, .. }
            if *status == DoneStatus::Completed && session_id.is_some() && *session_id != session)),
        "{events:?}"
    );
}

async fn wait_probe_lines(path: &std::path::Path, count: usize) -> Vec<serde_json::Value> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let lines: Vec<_> = std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect();
            if lines.len() >= count {
                return lines;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Pi probe must reach the expected barrier")
}

#[tokio::test]
#[ignore = "requires Pi >= 0.85.1 installed; uses only a local mock provider"]
async fn real_pi_steering_bursts_share_the_next_model_call() {
    let (dir, harness) = isolated_pi();
    let cwd = dir.path();
    let (tx, steering) = mpsc::channel(8);
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        steering,
        interrupt: CancellationToken::new(),
        request_input: Box::new(|_| oneshot::channel().1),
        turn: Default::default(),
    };
    let request = RunRequest {
        prompt: "burst hold".into(),
        harness: None,
        model: Some("zeron-probe/mock".into()),
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        access: Default::default(),
        plan: false,
        code_mode: false,
        zeron_mcp_only: false,
        resume: None,
        attachments: vec![],
        worktree: None,
        mcp: None,
        env: Default::default(),
        extra_mcp: Vec::new(),
        system_instructions: None,
        disable_native_subagents: false,
    };
    let mut stream = harness.run(request, controls).await.unwrap();
    let calls = cwd.join("probe-model-calls.jsonl");
    let inputs = cwd.join("probe-inputs.jsonl");
    assert_eq!(
        wait_probe_lines(&calls, 1).await[0],
        serde_json::json!(["burst hold"])
    );
    let burst: Vec<_> = (0..40).map(|i| format!("burst-{}", i / 2)).collect();
    for (i, prompt) in burst.iter().enumerate() {
        tx.send(SteerMessage {
            prompt: prompt.clone(),
            message_id: Some(format!("burst-user-{i}")),
            attachments: Vec::new(),
            config: None,
        })
        .await
        .unwrap();
    }
    assert_eq!(
        wait_probe_lines(&inputs, burst.len()).await,
        burst
            .iter()
            .map(|s| serde_json::json!(s))
            .collect::<Vec<_>>()
    );
    assert_eq!(wait_probe_lines(&calls, 1).await.len(), 1);
    std::fs::write(cwd.join("probe-release-initial"), "").unwrap();
    let snapshot = wait_probe_lines(&calls, 2).await;
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[1], serde_json::json!(burst));
    let late = vec!["late-1", "late-2", "late-3"];
    for prompt in &late {
        tx.send(SteerMessage::text(*prompt)).await.unwrap();
    }
    drop(tx);
    wait_probe_lines(&inputs, burst.len() + late.len()).await;
    assert_eq!(wait_probe_lines(&calls, 2).await.len(), 2);
    std::fs::write(cwd.join("probe-release-burst"), "").unwrap();
    let snapshot = wait_probe_lines(&calls, 3).await;
    assert_eq!(snapshot.len(), 3);
    assert_eq!(snapshot[2], serde_json::json!(late));
    std::fs::write(cwd.join("probe-release-late"), "").unwrap();
    let mut confirmed = 0;
    let mut done = vec![];
    let mut text = String::new();
    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                AgentEvent::Steered { .. } => confirmed += 1,
                AgentEvent::Done { status, .. } => done.push(status),
                AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(confirmed, burst.len() + late.len());
    assert_eq!(done, vec![DoneStatus::Completed]);
    assert_eq!(
        text,
        format!(
            "MOCK:burst holdMOCK:{}MOCK:{}",
            burst.join("|"),
            late.join("|")
        )
    );
    assert_eq!(wait_probe_lines(&calls, 3).await.len(), 3);
}

// Unlike the extension-provided model above, models.json also works in a child
// with extension discovery disabled. No real provider credentials are needed.
#[tokio::test]
#[ignore = "requires Pi >= 0.85.1 and Node; uses only a loopback model"]
async fn real_pi_workers_enforce_mode_capacity_and_independent_lifetimes() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncBufReadExt, BufReader};
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let agent = cwd.join("agent");
    std::fs::create_dir(&agent).unwrap();
    std::fs::write(cwd.join("fixture.txt"), "child-only-file-content").unwrap();
    std::fs::write(
        agent.join("settings.json"),
        r#"{"defaultProvider":"worker-probe","defaultModel":"mock","retry":{"enabled":false}}"#,
    )
    .unwrap();
    let mut server = tokio::process::Command::new("node")
        .arg(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/pi-worker-model.mjs"),
        )
        .current_dir(cwd)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut out = BufReader::new(server.stdout.take().unwrap()).lines();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), out.next_line())
            .await
            .unwrap()
            .unwrap()
            .as_deref(),
        Some("ready")
    );
    let harness = PiHarness::new()
        .with_agent_dir(agent)
        .with_session_store(cwd.join("index"));
    let models = harness.models().await.unwrap();
    assert_eq!(models[0].id, "default");
    assert!(models[0].default);
    assert_eq!(models[0].description.as_deref(), Some("worker-probe/mock"));
    assert!(models.iter().any(|model| model.id == "worker-probe/mock"));
    let mut resume = None;
    let mut reviewer = None;
    for (mode, expected) in [
        ("off", "not available"),
        ("manual", "declined"),
        ("auto", "parent completed"),
        ("resume", "parent resumed"),
        ("background", "parent firstcombined"),
    ] {
        let confirmations = Arc::new(AtomicUsize::new(0));
        let asked = confirmations.clone();
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            steering: mpsc::channel(8).1,
            interrupt: CancellationToken::new(),
            request_input: Box::new(move |questions| {
                asked.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = oneshot::channel();
                tx.send(vec![UserInputAnswer {
                    question_id: questions[0].id.clone(),
                    labels: vec!["No".into()],
                }])
                .unwrap();
                rx
            }),
            turn: Default::default(),
        };
        let mut req: RunRequest = serde_json::from_value(serde_json::json!({
            "prompt": format!("probe-{mode}"), "cwd": cwd,
            "model": if mode == "off" { "default" } else { "worker-probe/mock" },
            "sandbox":"workspace-write", "autoApprove":true,
        }))
        .unwrap();
        if mode != "off" {
            req.model_options
                .insert("pi_workers_enabled".into(), "on".into());
        }
        if mode == "manual" {
            req.model_options
                .insert("pi_delegation".into(), "manual".into());
        }
        req.model_options
            .insert("pi_workers_chat".into(), "workers-live".into());
        req.resume = resume.take();
        req.env.insert("PI_OFFLINE".into(), "1".into());
        let turn = controls.turn.clone();
        let mut stream = harness.run(req, controls).await.unwrap();
        let events = tokio::time::timeout(Duration::from_secs(45), async {
            use zeron_harness::{
                NativeChildOperation::{Interrupt, Steer},
                NativeChildRequest,
            };
            let mut events = Vec::new();
            let mut acks = Vec::new();
            while let Some(event) = stream.next().await {
                let event = event.unwrap();
                // Once both workers are blocked inside the model, the parent
                // starts its first wait. Use the same controls as the desktop.
                if mode == "auto"
                    && acks.is_empty()
                    && let AgentEvent::ToolCall {
                        call:
                            zeron_proto::ToolCall::Unknown {
                                name,
                                input: Some(args),
                            },
                        ..
                    } = &event
                    && name == "pi_wait_agent"
                {
                    let explorer = args["id"].as_str().unwrap();
                    for op in [Steer("steer-beta".into()), Interrupt] {
                        let stop = matches!(op, Interrupt);
                        let (child, sender) = turn
                            .native_child(|id| (id == explorer) == stop)
                            .expect("both workers live");
                        let (response, answer) = oneshot::channel();
                        sender
                            .send(NativeChildRequest {
                                child,
                                operation: op,
                                response,
                            })
                            .await
                            .unwrap();
                        acks.push(answer);
                    }
                }
                events.push(event);
            }
            assert_eq!(acks.len(), if mode == "auto" { 2 } else { 0 }, "{events:?}");
            for ack in acks {
                ack.await.unwrap().unwrap();
            }
            events
        })
        .await
        .unwrap();
        let parent: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(parent, expected, "{mode}: {events:?}");
        assert_eq!(
            confirmations.load(Ordering::Relaxed),
            usize::from(mode == "manual")
        );
        let workers: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolCall { id, call } if call.is_subagent_spawn() => Some(id),
                _ => None,
            })
            .collect();
        assert!(turn.native_child(|_| true).is_none());
        if mode == "background" {
            assert_eq!(workers.len(), 1);
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, AgentEvent::Done { .. }))
                    .count(),
                1
            );
            continue;
        }
        if mode == "resume" {
            assert!(workers.is_empty(), "do not create a second chip on resume");
            assert!(events.iter().any(|e| matches!(e,
                AgentEvent::Subagent {parent_tool_use_id, event}
                if Some(parent_tool_use_id) == reviewer.as_ref() && matches!(event.as_ref(), AgentEvent::TextDelta{text} if text.contains("beta resumed"))
            )), "{events:?}");
            continue;
        }
        if mode != "auto" {
            assert!(workers.is_empty());
            continue;
        }
        assert_eq!(workers.len(), 2, "{events:?}");
        let models: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolCall { call, .. } if call.is_subagent_spawn() => {
                    call.subagent_model()
                }
                _ => None,
            })
            .collect();
        assert_eq!(models, ["worker-probe/mock", "worker-probe/mock-review"]);
        assert_ne!(workers[0], workers[1]);
        reviewer = Some(workers[1].to_owned());
        for (owner, status) in workers
            .into_iter()
            .zip([DoneStatus::Interrupted, DoneStatus::Completed])
        {
            let child: Vec<_> = events
                .iter()
                .filter_map(|e| match e {
                    AgentEvent::Subagent {
                        parent_tool_use_id,
                        event,
                    } if parent_tool_use_id == owner => Some(event.as_ref()),
                    _ => None,
                })
                .collect();
            let terminal: Vec<_> = child
                .iter()
                .filter_map(|e| match e {
                    AgentEvent::Done { status, .. } => Some(status),
                    _ => None,
                })
                .collect();
            assert_eq!(terminal, [&status], "{child:?}");
            let saw_private_read = child.iter().any(|e| {
                matches!(e, AgentEvent::ToolResult {output:Some(o),..} if o.contains("child-only-file-content"))
            });
            assert_eq!(saw_private_read, status == DoneStatus::Completed);
        }
        let Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            session_id: Some(id),
            ..
        }) = events.last()
        else {
            panic!("expected a resumable parent: {events:?}")
        };
        resume = Some(id.clone());
    }
    server.kill().await.unwrap();
}
