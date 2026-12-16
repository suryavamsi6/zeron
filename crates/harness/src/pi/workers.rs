//! Zeron-owned Pi worker identities. Ordinary Pi tool calls, extension UI text
//! and transcript replays can never create a child document or target controls.
//! The extension reports ordered, per-launch tagged frames through Pi's existing
//! RPC transport. User controls travel *out* over a dedicated loopback stream,
//! never as slash commands, model inputs, or unredacted command-line arguments.
use super::{
    mcp::write_private_file,
    normalize::{Normalizer, string},
};
use crate::{
    HarnessError, NativeChildOperation, NativeChildRequest, TurnControl, scratch::ScratchDir,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use zeron_proto::{AgentEvent, DoneStatus, RunRequest, ToolCall};

const PREFIX: &str = "zeron-pi-worker:";
const CONFIG: &str = "const WORKER_CONFIG = null;";
const SOURCE: &str = include_str!("zeron-pi-workers/workers.mjs");
const READER: &str = include_str!("zeron-pi-workers/worker-reader.mjs");
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn auto(request: &RunRequest) -> bool {
    request
        .model_options
        .get("pi_delegation")
        .is_some_and(|v| v == "auto")
}

pub(super) fn enabled(request: &RunRequest) -> bool {
    !request.disable_native_subagents
        && request
            .model_options
            .get("pi_workers_enabled")
            .is_some_and(|v| v == "on")
        && request
            .model_options
            .get("pi_workers_chat")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
}

pub(super) fn notification(frame: &Value) -> Option<&str> {
    if frame["type"] != "extension_ui_request" || frame["method"] != "notify" {
        return None;
    }
    string(frame, "message").strip_prefix(PREFIX)
}

struct Ack {
    id: String,
    request_id: String,
    result: Result<(), String>,
}

pub(super) struct Workers {
    _scratch: ScratchDir,
    controls: JoinHandle<()>,
    turn: TurnControl,
    acks: mpsc::Sender<Ack>,
    nonce: String,
    running: HashMap<String, Normalizer>,
    seen: HashSet<String>,
}
impl Drop for Workers {
    fn drop(&mut self) {
        self.controls.abort();
        for id in self.running.keys() {
            self.turn.set_native_child_running(id, false);
        }
    }
}

impl Workers {
    pub(super) async fn attach(
        request: &RunRequest,
        args: &mut Vec<String>,
        turn: TurnControl,
        disable_mcp: bool,
    ) -> Result<Self, HarnessError> {
        let scratch = ScratchDir::new("pi-workers")?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let module = scratch.path().join("workers.mjs");
        let reader = scratch.path().join("worker-reader.mjs");
        let config = scratch.path().join("launch.json");
        let payload = json!({
            "nonce": nonce,
            "port": listener.local_addr()?.port(),
            "mode": if auto(request) { "auto" } else { "manual" },
            "chatId": request.model_options.get("pi_workers_chat").and_then(Value::as_str).unwrap_or(""),
            "disableMcp": disable_mcp,
            "readerPath": reader,
        });
        write_private_file(&config, payload.to_string().as_bytes())?;
        let path = json!(config);
        let init = format!(
            "import {{ readFileSync as zread, unlinkSync as zunlink }} from 'node:fs';\n\
             const WORKER_CONFIG = JSON.parse(zread({path}, 'utf8'));\n\
             zunlink({path});"
        );
        debug_assert!(SOURCE.contains(CONFIG));
        write_private_file(&module, SOURCE.replacen(CONFIG, &init, 1).as_bytes())?;
        write_private_file(&reader, READER.as_bytes())?;
        args.push("--extension".into());
        args.push(module.to_string_lossy().into_owned());
        let (tx, rx) = mpsc::channel(8);
        let (acks, acknowledgments) = mpsc::channel(16);
        turn.enable_native_children(tx);
        let controls = tokio::spawn(serve(listener, nonce.clone(), rx, acknowledgments));
        Ok(Self {
            _scratch: scratch,
            controls,
            turn,
            acks,
            nonce,
            running: HashMap::new(),
            seen: HashSet::new(),
        })
    }

    pub(super) fn active(&self) -> bool {
        !self.running.is_empty()
    }

    pub(super) fn receive(&mut self, message: &str) -> Vec<AgentEvent> {
        let Some(json) = message
            .strip_prefix(&self.nonce)
            .and_then(|s| s.strip_prefix(':'))
        else {
            return vec![];
        };
        let Ok(data) = serde_json::from_str::<Value>(json) else {
            return vec![];
        };
        let id = string(&data, "id");
        if !valid_id(id) {
            return vec![];
        }
        match string(&data, "kind") {
            "ack" => {
                let _ = self.acks.try_send(Ack {
                    id: id.into(),
                    request_id: string(&data, "requestId").into(),
                    result: data["error"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map_or(Ok(()), |s| Err(s.chars().take(256).collect())),
                });
                vec![]
            }
            "start" | "reopen" => self.start(id, &data),
            "input" if self.running.contains_key(id) => {
                let text = string(&data, "text").chars().take(8192).collect();
                vec![tag(id, AgentEvent::UserMessage { text })]
            }
            "frame" => {
                let Some(worker) = self.running.get_mut(id) else {
                    return vec![];
                };
                let mut frame = data["frame"].clone();
                if matches!(
                    string(&frame, "toolName"),
                    "worker_read" | "worker_grep" | "worker_find" | "worker_ls"
                ) {
                    frame["toolName"] = string(&frame, "toolName")
                        .trim_start_matches("worker_")
                        .into();
                }
                worker
                    .map(&frame)
                    .into_iter()
                    .map(|event| tag(id, event))
                    .collect()
            }
            "finish" => self.finish(id, string(&data, "status"), string(&data, "error")),
            _ => vec![],
        }
    }

    fn start(&mut self, id: &str, data: &Value) -> Vec<AgentEvent> {
        let role = string(data, "role");
        let task: String = string(data, "task").chars().take(8192).collect();
        let model: String = string(data, "model").chars().take(256).collect();
        let reopen = data["kind"] == "reopen";
        if !matches!(role, "Explorer" | "Reviewer" | "Planner" | "Worker")
            || self.running.len() >= 2
            || self.running.contains_key(id)
            || (!reopen && self.seen.contains(id))
        {
            return vec![];
        }
        self.seen.insert(id.into());
        self.running.insert(id.into(), Normalizer::default());
        self.turn.set_native_child_running(id, true);
        // The engine only accepts child events *after* the spawn card. A
        // resumed worker already owns a card in the persisted parent document.
        let mut out = vec![];
        if !reopen {
            let description: String = task
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(140)
                .collect();
            out.push(AgentEvent::ToolCall {
                id: id.into(),
                call: ToolCall::Unknown {
                    name: format!("Agent: {role} · {description}"),
                    input: Some(
                        json!({"subagent_type":role, "description":description, "model":model}),
                    ),
                },
            });
            out.push(AgentEvent::ToolResult {
                id: id.into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: vec![],
                image_payloads: vec![],
                exit_code: None,
            });
        }
        out.push(tag(id, AgentEvent::UserMessage { text: task }));
        out
    }

    fn finish(&mut self, id: &str, status: &str, detail: &str) -> Vec<AgentEvent> {
        let Some(child) = self.running.remove(id) else {
            return vec![];
        };
        self.turn.set_native_child_running(id, false);
        let status = match status {
            "done" => child.status(),
            "interrupted" => DoneStatus::Interrupted,
            _ => DoneStatus::Errored,
        };
        let error = match status {
            DoneStatus::Completed => None,
            DoneStatus::Interrupted => Some("Pi worker interrupted".into()),
            _ if detail.is_empty() => child.error.or_else(|| Some("Pi worker failed".into())),
            _ => Some(detail.chars().take(512).collect()),
        };
        vec![tag(
            id,
            AgentEvent::Done {
                status,
                result: None,
                error,
                session_id: Some(id.into()),
            },
        )]
    }

    pub(super) fn shutdown(&mut self) -> Vec<AgentEvent> {
        self.running
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|id| self.finish(&id, "interrupted", ""))
            .collect()
    }
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("pi_worker_").is_some_and(|suffix| {
        suffix.len() == 32
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn tag(id: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: id.into(),
        event: Box::new(event),
    }
}

// Accept one authenticated extension for this launch. Nothing is written to
// unverified sockets, and the listener closes before any command is sent.
async fn authenticate(listener: TcpListener, nonce: &str) -> std::io::Result<TcpStream> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut hello = Vec::new();
        let mut input = BufReader::new((&mut stream).take(256));
        if matches!(
            timeout(Duration::from_secs(1), input.read_until(b'\n', &mut hello)).await,
            Ok(Ok(_))
        ) && hello.last() == Some(&b'\n')
            && serde_json::from_slice::<Value>(&hello).is_ok_and(|v| v["nonce"] == nonce)
        {
            return Ok(stream);
        }
    }
}

async fn serve(
    listener: TcpListener,
    nonce: String,
    mut requests: mpsc::Receiver<NativeChildRequest>,
    mut acks: mpsc::Receiver<Ack>,
) {
    let Ok(Ok(mut stream)) =
        timeout(Duration::from_secs(120), authenticate(listener, &nonce)).await
    else {
        return;
    };
    // Route replies independently: slow steering of one worker must never
    // hold up Stop for another, or close their shared link on an ACK timeout.
    let mut pending: HashMap<String, (tokio::time::Instant, NativeChildRequest)> = HashMap::new();
    loop {
        let now = tokio::time::Instant::now();
        let next = pending
            .values()
            .map(|(due, _)| *due)
            .min()
            .unwrap_or(now + COMMAND_TIMEOUT);
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { return; };
                if request.response.is_closed() { continue; }
                if pending.len() >= 8 {
                    let _ = request.response.send(Err("Pi worker controls busy".into()));
                    continue;
                }
                let key = uuid::Uuid::new_v4().simple().to_string();
                let (action, text) = match &request.operation {
                    NativeChildOperation::Interrupt => ("stop", ""),
                    // Even a fully JSON-escaped message must fit the package's
                    // 64 KiB record limit. Reject here, without touching the socket.
                    NativeChildOperation::Steer(text) if text.len() > 8_000 || text.trim().is_empty() => {
                        let _ = request.response.send(Err("Pi steering requires 1 to 8,000 UTF-8 bytes of nonblank text".into()));
                        continue;
                    }
                    NativeChildOperation::Steer(text) => ("steer", text.as_str()),
                };
                let line = json!({"requestId":key, "id":request.child, "action":action, "text":text});
                if !matches!(timeout(COMMAND_TIMEOUT, stream.write_all(format!("{line}\n").as_bytes())).await, Ok(Ok(()))) {
                    // A partial JSON record cannot safely be retried.
                    let _ = request.response.send(Err("Pi worker channel closed".into()));
                    return;
                }
                pending.insert(key, (tokio::time::Instant::now()+COMMAND_TIMEOUT, request));
            }
            ack = acks.recv() => {
                let Some(ack) = ack else { return; };
                if pending.get(&ack.request_id).is_some_and(|(_, request)| request.child == ack.id)
                    && let Some((_, request)) = pending.remove(&ack.request_id)
                {
                    let _ = request.response.send(ack.result);
                }
            }
            _ = tokio::time::sleep_until(next), if !pending.is_empty() => {
                let now = tokio::time::Instant::now();
                for (_, (_, request)) in pending.extract_if(|_, (due, _)| *due <= now) {
                    let _ = request.response.send(Err("Pi worker did not acknowledge the command".into()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    const A: &str = "pi_worker_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "pi_worker_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    async fn attach() -> Workers {
        let request: RunRequest = serde_json::from_value(json!({
            "modelOptions": {"pi_workers_chat":"chat", "pi_workers_enabled":"on"},
            "prompt":"investigate", "cwd":".", "sandbox":"read-only",
        }))
        .unwrap();
        let mut args = vec![];
        let workers = Workers::attach(&request, &mut args, TurnControl::default(), true)
            .await
            .unwrap();
        assert_eq!(args[0], "--extension");
        let module = std::fs::read_to_string(&args[1]).unwrap();
        assert!(!module.contains(&workers.nonce));
        assert!(!module.contains(CONFIG));
        workers
    }

    fn send(workers: &mut Workers, event: Value) -> Vec<AgentEvent> {
        let message = format!("{}:{}", workers.nonce, event);
        workers.receive(&message)
    }

    #[tokio::test]
    async fn worker_card_shows_selected_model_and_rejects_unknown_roles() {
        let mut w = attach().await;
        assert!(send(&mut w, json!({"kind":"start","id":A,"role":"Unknown"})).is_empty());
        assert!(!w.active());
        let events = send(
            &mut w,
            json!({"kind":"start","id":A,"role":"Worker","task":"Propose a patch","model":"probe/custom"}),
        );
        assert!(matches!(events.as_slice(), [
            AgentEvent::ToolCall {id, call},
            AgentEvent::ToolResult {is_error:false,..},
            AgentEvent::Subagent {parent_tool_use_id,..}
        ] if id==A && parent_tool_use_id==A && call.is_subagent_spawn() && call.subagent_model()==Some("probe/custom")
            && matches!(call, ToolCall::Unknown { input:Some(input), .. } if input["subagent_type"]=="Worker")));
        assert!(w.turn.native_child(|id| id == A).is_some());
        let done = send(&mut w, json!({"kind":"finish","id":A,"status":"done"}));
        assert!(matches!(done.as_slice(), [AgentEvent::Subagent {event,..}]
            if matches!(event.as_ref(), AgentEvent::Done {status:DoneStatus::Completed,..})));
        assert!(w.turn.native_child(|id| id == A).is_none());
    }

    #[tokio::test]
    async fn untrusted_or_duplicate_events_cannot_register_or_reopen_workers() {
        let mut w = attach().await;
        let start =
            json!({"kind":"start","id":A,"task":"Read src", "role":"Explorer", "model":"my/model"});
        assert!(w.receive(&format!("wrong:{start}")).is_empty());
        assert!(
            send(
                &mut w,
                json!({"kind":"start","id":"../other","role":"Explorer"})
            )
            .is_empty()
        );
        assert!(!w.active());
        let events = send(&mut w, start.clone());
        assert!(matches!(events.as_slice(), [
            AgentEvent::ToolCall {id, call},
            AgentEvent::ToolResult {is_error:false,..},
            AgentEvent::Subagent {parent_tool_use_id,..}
        ] if id==A && parent_tool_use_id == A && call.is_subagent_spawn() && call.subagent_model() == Some("my/model")));
        assert!(send(&mut w, start.clone()).is_empty());
        send(&mut w, json!({"kind":"start","id":B,"role":"Reviewer"}));
        assert!(w.turn.native_child(|id| id == A).is_some());
        let frame = json!({"kind":"frame","id":A,"frame":{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"private"}}});
        let text = send(&mut w, frame.clone());
        assert!(
            matches!(text.as_slice(), [AgentEvent::Subagent {parent_tool_use_id,event}] if
            parent_tool_use_id==A && matches!(event.as_ref(), AgentEvent::TextDelta {text} if text=="private"))
        );
        let done = json!({"kind":"finish","id":A,"status":"interrupted"});
        assert!(matches!(send(&mut w,done.clone()).as_slice(),
            [AgentEvent::Subagent {event,..}] if matches!(event.as_ref(), AgentEvent::Done {status:DoneStatus::Interrupted,..})));
        assert!(send(&mut w, done).is_empty());
        assert!(send(&mut w, frame).is_empty());
        assert!(send(&mut w, start).is_empty());
        assert!(w.turn.native_child(|id| id == A).is_none());
        assert!(w.turn.native_child(|id| id == B).is_some());
        let resumed = send(
            &mut w,
            json!({"kind":"reopen","id":A,"role":"Explorer","task":"follow up"}),
        );
        assert!(
            matches!(resumed.as_slice(), [AgentEvent::Subagent {parent_tool_use_id,..}] if parent_tool_use_id==A)
        );
        assert_eq!(w.shutdown().len(), 2);
        assert!(!w.active());
    }

    #[tokio::test]
    async fn controls_require_one_authenticated_loopback_peer_and_matching_ack() {
        let mut w = attach().await;
        let payload: Value =
            serde_json::from_slice(&std::fs::read(w._scratch.path().join("launch.json")).unwrap())
                .unwrap();
        let addr = (
            std::net::Ipv4Addr::LOCALHOST,
            payload["port"].as_u64().unwrap() as u16,
        );
        let mut other = TcpStream::connect(addr).await.unwrap();
        other.write_all(b"{\"nonce\":\"invalid\"}\n").await.unwrap();
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(format!("{}\n", json!({"nonce":w.nonce})).as_bytes())
            .await
            .unwrap();
        send(
            &mut w,
            json!({"kind":"start","id":A,"task":"Read src", "role":"Explorer"}),
        );
        let (child, sender) = w.turn.native_child(|id| id == A).unwrap();
        let (response, mut reply) = oneshot::channel();
        sender
            .send(NativeChildRequest {
                child,
                operation: NativeChildOperation::Steer("review".into()),
                response,
            })
            .await
            .unwrap();
        let mut line = String::new();
        let mut stream = BufReader::new(stream);
        timeout(Duration::from_secs(2), stream.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(frame["id"], A);
        assert_eq!(frame["action"], "steer");
        assert_eq!(frame["text"], "review");
        assert_eq!(other.read(&mut [0u8; 8]).await.unwrap(), 0);
        send(
            &mut w,
            json!({"kind":"ack", "id":B, "requestId":frame["requestId"]}),
        );
        assert!(reply.try_recv().is_err());
        send(
            &mut w,
            json!({"kind":"ack", "id":A, "requestId":frame["requestId"]}),
        );
        assert_eq!(reply.await.unwrap(), Ok(()));

        // An unacknowledged request must not drop the socket and terminate a sibling.
        let (response, late) = oneshot::channel();
        sender
            .send(NativeChildRequest {
                child: A.into(),
                operation: NativeChildOperation::Steer("delayed".into()),
                response,
            })
            .await
            .unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        let old: Value = serde_json::from_str(&line).unwrap();
        tokio::time::pause();
        tokio::time::advance(COMMAND_TIMEOUT + Duration::from_millis(5)).await;
        assert!(late.await.unwrap().unwrap_err().contains("acknowledge"));
        tokio::time::resume();
        send(&mut w, json!({"kind":"start","id":B,"role":"Reviewer"}));
        // Oversize (including multi-byte or heavily escaped) inputs must not
        // reach the socket: the next frame must still be B's interrupt.
        for text in ["€".repeat(2667), "\0".repeat(65_000), "  ".to_string()] {
            let (response, rejected) = oneshot::channel();
            sender
                .send(NativeChildRequest {
                    child: A.into(),
                    operation: NativeChildOperation::Steer(text),
                    response,
                })
                .await
                .unwrap();
            assert!(rejected.await.unwrap().unwrap_err().contains("8,000"));
        }
        let (response, mut second) = oneshot::channel();
        sender
            .send(NativeChildRequest {
                child: B.into(),
                operation: NativeChildOperation::Interrupt,
                response,
            })
            .await
            .unwrap();
        line.clear();
        timeout(Duration::from_secs(2), stream.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let next: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(next["id"], B);
        assert_eq!(next["action"], "stop");
        send(
            &mut w,
            json!({"kind":"ack", "id":A, "requestId":old["requestId"]}),
        );
        assert!(second.try_recv().is_err());
        send(
            &mut w,
            json!({"kind":"ack", "id":B, "requestId":next["requestId"]}),
        );
        assert_eq!(second.await.unwrap(), Ok(()));
    }
}
