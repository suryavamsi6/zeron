//! DSH's session tree and the desktop's flat, chat-owned Subagents lane.
//! The SDK names a child in its *parent's* catalog, not in the started edge.
//! Never pair spawns with tool calls by arrival order: siblings run concurrently.
use std::collections::HashMap;

use serde_json::{Value, json};
use zeron_proto::{AgentEvent, DoneStatus, HarnessId, ToolCall};

#[derive(Default)]
pub(super) struct Subagents {
    children: HashMap<String, Child>,
    // A failed/rejected delegation has no catalog row. Retain its ordinary
    // tool call until the result tells us whether the SDK made a local child.
    launches: HashMap<String, ToolCall>,
}

#[derive(Default)]
struct Child {
    parent: String,
    path: String,
    label: String,
    model: String,
    provider: String,
    opened: bool,
    settled: bool,
    saw_text: bool,
    saw_error: bool,
}

impl Subagents {
    pub(super) fn contains(&self, id: &str) -> bool {
        self.children.contains_key(id)
    }

    pub(super) fn started(&mut self, root: &str, parent: &str, child: &str) {
        if child == root || (parent != root && !self.contains(parent)) {
            return;
        }
        self.children.entry(child.into()).or_insert_with(|| Child {
            parent: parent.into(),
            ..Child::default()
        });
    }

    pub(super) fn descriptor(&mut self, id: &str, data: &Value) {
        if let Some(child) = self.children.get_mut(id)
            && !child.opened
        {
            child.label = field(data, "label");
            child.model = field(data, "agentModel");
            child.provider = field(data, "provider");
        }
    }

    pub(super) fn catalog(&mut self, parent: &str, data: &Value) -> Vec<AgentEvent> {
        let Some(id) = data["childId"].as_str() else {
            return vec![];
        };
        // Nested envelopes are not independently routable by the engine.
        // Project every local child at the chat level, retaining the SDK's
        // slash-separated path so the lane shows e.g. review/tests.
        let prefix = self.children.get(parent).map(|p| p.path.clone());
        let Some(child) = self.children.get_mut(id) else {
            return vec![];
        };
        if child.parent != parent || child.opened || data["mode"] == "external" {
            return vec![];
        }
        let name = field(data, "name");
        child.path = match prefix {
            Some(prefix) if !prefix.is_empty() && !name.is_empty() => format!("{prefix}/{name}"),
            _ => name,
        };
        if child.label.is_empty() {
            child.label = field(data, "label");
        }
        child.open(id)
    }

    pub(super) fn launch(&mut self, id: String, call: ToolCall) {
        self.launches.insert(id, call);
    }

    pub(super) fn end_turn(&mut self) {
        // An interrupted call might never produce a result. Do not retain its
        // prompt for the rest of a long-running session.
        self.launches.clear();
    }

    pub(super) fn launch_result(
        &mut self,
        id: &str,
        data: &Value,
        out: &mut Vec<AgentEvent>,
    ) -> bool {
        let Some(call) = self.launches.remove(id) else {
            return false;
        };
        // A local activation is already represented by its native Agent chip.
        // Retain the real tool pair for denials, failures and external providers.
        if data["message"]["isError"] == false
            && data["meta"]["kind"] == "activation"
            && let Some(name) = data["meta"]["name"].as_str()
            && !name.is_empty()
            && self.children.values().any(|child| child.path == name)
        {
            return true;
        }
        out.push(AgentEvent::ToolCall {
            id: id.into(),
            call,
        });
        false
    }

    pub(super) fn route(&mut self, id: &str, events: Vec<AgentEvent>) -> Vec<AgentEvent> {
        let Some(child) = self.children.get_mut(id) else {
            return vec![];
        };
        if events.is_empty() {
            return vec![];
        }
        let mut out = child.open(id);
        for event in events {
            if child.settled {
                // A continued child reuses its session and transcript. A late
                // delta or another finish must not reopen a frozen document.
                if !matches!(event, AgentEvent::UserMessage { .. }) {
                    continue;
                }
                child.settled = false;
                child.saw_text = false;
                child.saw_error = false;
            }
            child.saw_text |= matches!(&event, AgentEvent::TextDelta { text } if !text.is_empty());
            child.saw_error |= matches!(&event, AgentEvent::Error { .. });
            out.push(tag(id, event));
        }
        out
    }

    pub(super) fn finished(&mut self, id: &str, data: &Value) -> Vec<AgentEvent> {
        let Some(child) = self.children.get_mut(id) else {
            return vec![];
        };
        if child.settled || data["parentSessionId"] != child.parent {
            return vec![];
        }
        let mut out = child.open(id);
        child.settled = true;
        let reason = data["stopReason"].as_str().unwrap_or("error");
        let status = match reason {
            "aborted" => DoneStatus::Interrupted,
            "completed" if data["status"] == "ok" => DoneStatus::Completed,
            _ => DoneStatus::Errored,
        };
        let result = content(&data["lastAssistantMessage"]);
        // Done.result is metadata; the transcript fold only consumes deltas.
        if !child.saw_text
            && let Some(text) = &result
        {
            out.push(tag(id, AgentEvent::TextDelta { text: text.clone() }));
        }
        let error = match status {
            DoneStatus::Interrupted => Some("DeepSeek subagent interrupted".into()),
            DoneStatus::Errored if !child.saw_error => {
                Some(format!("DeepSeek subagent failed: {reason}"))
            }
            _ => None,
        };
        out.push(tag(
            id,
            AgentEvent::Done {
                status,
                result,
                error,
                session_id: Some(id.into()),
            },
        ));
        out
    }
}

impl Child {
    fn open(&mut self, id: &str) -> Vec<AgentEvent> {
        if self.opened {
            return vec![];
        }
        self.opened = true;
        let title = match (self.path.as_str(), self.label.as_str()) {
            ("", "") => id,
            ("", label) => label,
            (path, "") => path,
            (path, label) if path == label => path,
            (path, label) => &format!("{path} · {label}"),
        };
        let mut input = json!({});
        if !self.model.is_empty() {
            input["model"] = self.model.clone().into();
        }
        if !self.provider.is_empty() {
            input["subagent_type"] = self.provider.clone().into();
        }
        vec![
            AgentEvent::ToolCall {
                id: id.into(),
                call: ToolCall::Unknown {
                    name: format!("Agent: {title}"),
                    input: Some(input),
                },
            },
            // The launch completes immediately. Child work outlives the
            // parent's turn, and is tracked separately by Subagent events.
            AgentEvent::ToolResult {
                id: id.into(),
                is_error: false,
                output: None,
                diff: None,
                preview_paths: vec![],
                image_payloads: vec![],
                exit_code: None,
            },
            // The engine requires a non-Done child event to open the live
            // document and stamp its ref, even for an immediate failure.
            tag(
                id,
                AgentEvent::SessionStarted {
                    harness: HarnessId::DeepSeek,
                    model: self.model.clone(),
                    tools: vec![],
                    cwd: String::new(),
                    session_id: id.into(),
                    assistant_message_id: String::new(),
                },
            ),
        ]
    }
}

fn tag(id: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: id.into(),
        event: Box::new(event),
    }
}

fn field(data: &Value, key: &str) -> String {
    data[key]
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(160)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn content(blocks: &Value) -> Option<String> {
    let text = blocks
        .as_array()?
        .iter()
        .filter(|b| b["type"] == "text" || b.get("type").is_none())
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

pub(super) fn message(data: &Value) -> Option<AgentEvent> {
    // Time, workspace and skill snapshots are also emitted as user/message.
    // Keep real prompts and inter-agent messages; never persist injected
    // model-only context as if it came from the user.
    match data["source"]["kind"].as_str() {
        Some("user" | "agent-message" | "subagent-settled") | None => {
            content(&data["content"]).map(|text| AgentEvent::UserMessage { text })
        }
        _ => None,
    }
}
