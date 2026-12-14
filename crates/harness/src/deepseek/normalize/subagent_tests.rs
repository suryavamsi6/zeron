use super::*;
use serde_json::json;
use zeron_doc::{
    MessagePart, MessageStatus, SegmentWriter, SessionDoc, SubagentStatus, fold_event_into_parts,
};
use zeron_proto::DoneStatus;

fn event(n: &mut Normalizer, session: &str, kind: &str, data: Value) -> Vec<AgentEvent> {
    n.notification(&json!({"method":"session.event", "params":{
        "sessionId":session, "event":{"type":kind,"data":data}
    }}))
    .unwrap()
}

fn start(n: &mut Normalizer, parent: &str, child: &str) {
    assert!(
        n.notification(&json!({"method":"subagent.started","params":{
            "parentSessionId":parent,"childSessionId":child
        }}))
        .unwrap()
        .is_empty()
    );
}

fn catalog(n: &mut Normalizer, parent: &str, child: &str, name: &str) -> Vec<AgentEvent> {
    event(
        n,
        parent,
        "subagent/catalog",
        json!({
            "version":3,"mode":"continuable","childId":child,"name":name,"label":"Check code"
        }),
    )
}

fn finish(n: &mut Normalizer, parent: &str, child: &str, reason: &str) -> Vec<AgentEvent> {
    n.notification(&json!({"method":"subagent.finished","params":{
        "parentSessionId":parent,"childSessionId":child,"stopReason":reason,
        "status":if reason=="completed" {"ok"} else {"error"},
        "lastAssistantMessage":[{"type":"reasoning","text":"hidden"},{"type":"text","text":"answer"}]
    }})).unwrap()
}

fn inner<'a>(event: &'a AgentEvent, id: &str) -> &'a AgentEvent {
    let AgentEvent::Subagent {
        parent_tool_use_id,
        event,
    } = event
    else {
        panic!("{event:?}")
    };
    assert_eq!(parent_tool_use_id, id);
    event
}

#[test]
fn subagent_native_launch_is_named_once_and_survives_the_parent_turn() {
    let mut n = Normalizer::new("root".into());
    assert!(
        event(
            &mut n,
            "root",
            "tool/call",
            json!({
                "name":"subagent", "callId":"tool", "arguments":"{}"
            })
        )
        .is_empty()
    );
    start(&mut n, "root", "child");
    event(
        &mut n,
        "child",
        "subagent/descriptor",
        json!({
            "version":3,"mode":"continuable","provider":"spawn","agentModel":"deepseek-flash",
            "label":"Check code","persona":"never in the chip"
        }),
    );
    let opened = catalog(&mut n, "root", "child", "reviewer");
    assert!(
        event(
            &mut n,
            "root",
            "tool/result",
            json!({
                "message":{"toolCallId":"tool","isError":false},
                "meta":{"kind":"activation","name":"reviewer"}
            })
        )
        .is_empty()
    );

    let parent = SessionDoc::init("chat").unwrap();
    let mut parts = vec![];
    for e in &opened {
        fold_event_into_parts(&mut parts, e);
    }
    let [
        MessagePart::Tool {
            call,
            resolved: true,
            subagent_status: Some(SubagentStatus::Running),
            ..
        },
    ] = parts.as_slice()
    else {
        panic!("expected one running chip: {parts:?}");
    };
    assert!(call.is_subagent_spawn());
    let call = zeron_doc::sanitize_tool_call(call);
    assert_eq!(call.subagent_model(), Some("deepseek-flash"));
    assert!(
        matches!(call, ToolCall::Unknown { name, .. } if name == "Agent: reviewer · Check code")
    );
    SegmentWriter::begin(&parent, "p", "device", 1)
        .unwrap()
        .finish(&parts, MessageStatus::Complete)
        .unwrap();
    assert!(parent.has_subagent_spawn("child"));
    assert!(
        parent
            .update_subagent_chip("child", Some("chat--sub--child"), Some("running"), None)
            .unwrap()
    );

    // A normal SDK launch returns control to the parent before child output.
    let child = SessionDoc::init("chat--sub--child").unwrap();
    let mut writer = SegmentWriter::begin(&child, "c", "device", 2).unwrap();
    let mut transcript = vec![];
    fold_event_into_parts(&mut transcript, inner(&opened[2], "child"));
    let prompt = event(
        &mut n,
        "child",
        "user/message",
        json!({
            "source":{"kind":"user"}, "content":[{"type":"text","text":"Review this"}]
        }),
    );
    assert!(
        matches!(inner(&prompt[0], "child"), AgentEvent::UserMessage { text } if text == "Review this")
    );
    assert!(event(&mut n, "child", "user/message", json!({
        "source":{"kind":"time-context","form":"snapshot"}, "content":[{"type":"text","text":"not user input"}]
    })).is_empty());
    let answer = event(
        &mut n,
        "child",
        "assistant/message",
        json!({
            "message":{"content":[{"type":"text","text":"answer"}]}
        }),
    );
    fold_event_into_parts(&mut transcript, inner(&answer[0], "child"));
    writer.sync(&transcript).unwrap();
    assert_eq!(
        child.read_entries().unwrap()[0].status,
        Some(MessageStatus::Streaming)
    );
    let done = finish(&mut n, "root", "child", "completed");
    assert_eq!(done.len(), 1, "do not replay the final answer");
    fold_event_into_parts(&mut transcript, inner(&done[0], "child"));
    writer.finish(&transcript, MessageStatus::Complete).unwrap();
    let saved = child.read_entries().unwrap();
    assert_eq!(saved[0].status, Some(MessageStatus::Complete));
    assert!(matches!(&saved[0].parts[..], [MessagePart::Text { text, .. }] if text == "answer"));
    fold_event_into_parts(&mut parts, &done[0]);
    assert!(matches!(
        parts[0],
        MessagePart::Tool {
            subagent_status: Some(SubagentStatus::Done),
            ..
        }
    ));
    assert!(
        parent
            .update_subagent_chip("child", None, Some("done"), None)
            .unwrap()
    );
    assert!(matches!(&parent.read_entries().unwrap()[0].parts[0],
        MessagePart::Tool { subagent_ref: Some(reference), subagent_status: Some(SubagentStatus::Done), .. }
        if reference == "chat--sub--child"));
    assert!(finish(&mut n, "root", "child", "completed").is_empty());
}

#[test]
fn subagent_interleaved_nested_children_get_distinct_chat_owned_paths() {
    let mut n = Normalizer::new("root".into());
    start(&mut n, "root", "root");
    start(&mut n, "unknown", "fake");
    assert!(catalog(&mut n, "root", "fake", "fake").is_empty());
    start(&mut n, "root", "a");
    start(&mut n, "root", "b");
    catalog(&mut n, "root", "b", "beta");
    catalog(&mut n, "root", "a", "alpha");
    start(&mut n, "a", "c");
    start(&mut n, "b", "c");
    assert!(catalog(&mut n, "b", "c", "other").is_empty());
    let nested = catalog(&mut n, "a", "c", "tests");
    assert!(
        matches!(&nested[0], AgentEvent::ToolCall { id, call: ToolCall::Unknown { name, .. } }
        if id == "c" && name == "Agent: alpha/tests · Check code")
    );
    assert!(catalog(&mut n, "a", "c", "tests").is_empty());
    assert!(finish(&mut n, "b", "c", "completed").is_empty());
    let failed = finish(&mut n, "a", "c", "max-tokens");
    assert!(matches!(inner(&failed[0], "c"), AgentEvent::TextDelta { text } if text == "answer"));
    assert!(
        matches!(inner(&failed[1], "c"), AgentEvent::Done { status: DoneStatus::Errored, error: Some(e), .. } if e.contains("max-tokens"))
    );
    assert!(n.error.is_none());
    let again = event(
        &mut n,
        "c",
        "user/message",
        json!({
            "source":{"kind":"agent-message"}, "content":[{"type":"text","text":"Continue"}]
        }),
    );
    assert!(matches!(
        inner(&again[0], "c"),
        AgentEvent::UserMessage { .. }
    ));
    let stopped = finish(&mut n, "a", "c", "aborted");
    assert!(
        matches!(inner(stopped.last().unwrap(), "c"), AgentEvent::Done {
        status: DoneStatus::Interrupted, error: Some(e), .. } if e.contains("interrupted"))
    );
}

#[test]
fn subagent_denials_and_descriptor_only_children_are_not_lost() {
    let mut n = Normalizer::new("root".into());
    event(
        &mut n,
        "root",
        "tool/call",
        json!({"callId":"denied","name":"subagent_fork","arguments":"{}"}),
    );
    let denied = event(
        &mut n,
        "root",
        "tool/result",
        json!({"message":{"toolCallId":"denied","isError":true}}),
    );
    assert!(
        matches!(denied.as_slice(), [AgentEvent::ToolCall { call, .. }, AgentEvent::ToolResult { is_error:true,.. }] if !call.is_subagent_spawn())
    );
    start(&mut n, "root", "x");
    event(
        &mut n,
        "x",
        "subagent/descriptor",
        json!({"label":"Check fallback"}),
    );
    let failed = event(
        &mut n,
        "x",
        "turn/end",
        json!({"reason":{"kind":"error","error":{"message":"offline"}}}),
    );
    assert!(
        matches!(&failed[0], AgentEvent::ToolCall {call:ToolCall::Unknown {name,..},..} if name == "Agent: Check fallback")
    );
    assert!(
        matches!(inner(failed.last().unwrap(), "x"), AgentEvent::Error { message } if message == "offline")
    );
    let done = finish(&mut n, "root", "x", "error");
    assert!(matches!(
        inner(done.last().unwrap(), "x"),
        AgentEvent::Done {
            status: DoneStatus::Errored,
            error: None,
            ..
        }
    ));
    assert!(n.error.is_none());
}
