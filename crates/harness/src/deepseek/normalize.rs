#[cfg(test)]
mod subagent_tests;
mod subagents;

use std::collections::HashMap;

use serde_json::Value;
use zeron_proto::{AgentEvent, TodoItem, TodoStatus, ToolCall};

use crate::HarnessError;

pub(super) struct Normalizer {
    session: String,
    children: subagents::Subagents,
    sequences: HashMap<String, u64>,
    pub error: Option<String>,
}

impl Normalizer {
    pub(super) fn new(session: String) -> Self {
        Self {
            session,
            children: subagents::Subagents::default(),
            sequences: HashMap::new(),
            error: None,
        }
    }

    pub(super) fn notification(&mut self, frame: &Value) -> Result<Vec<AgentEvent>, HarnessError> {
        let method = frame["method"].as_str().unwrap_or("");
        let params = &frame["params"];
        if method == "subagent.started" {
            let parent = required(params, "parentSessionId")?;
            let child = required(params, "childSessionId")?;
            self.children.started(&self.session, parent, child);
            return Ok(vec![]);
        }
        if method == "subagent.finished" {
            let child = required(params, "childSessionId")?;
            return Ok(self.children.finished(child, params));
        }
        if method != "session.event" {
            return Ok(vec![]);
        }
        let session = required(params, "sessionId")?;
        if session != self.session && !self.children.contains(session) {
            return Ok(vec![]);
        }
        let event = &params["event"];
        if let Some(seq) = event["seq"].as_u64() {
            if self.sequences.get(session).is_some_and(|last| seq <= *last) {
                return Ok(vec![]);
            }
            self.sequences.insert(session.into(), seq);
        }
        let data = &event["data"];
        let mut result = Vec::new();
        let kind = required(event, "type")?;
        if kind == "turn/end" && session == self.session {
            self.children.end_turn();
        }
        match kind {
            "subagent/descriptor" => self.children.descriptor(session, data),
            "subagent/catalog" => return Ok(self.children.catalog(session, data)),
            "assistant/message" => {
                let mut recorded = false;
                if let Some(stream) = data["stream"].as_array() {
                    for record in stream {
                        let reasoning = match record["type"].as_str() {
                            Some("text-chunks") => false,
                            Some("reasoning-chunks") => true,
                            _ => continue,
                        };
                        let texts = record["texts"].as_array().ok_or_else(|| {
                            HarnessError::Protocol("Invalid SDK assistant stream".into())
                        })?;
                        for text in texts {
                            let text = text
                                .as_str()
                                .ok_or_else(|| {
                                    HarnessError::Protocol("Invalid SDK assistant delta".into())
                                })?
                                .to_owned();
                            result.push(if reasoning {
                                AgentEvent::ReasoningDelta { text }
                            } else {
                                AgentEvent::TextDelta { text }
                            });
                            recorded = true;
                        }
                    }
                }
                if !recorded {
                    let blocks = data["message"]["content"].as_array().ok_or_else(|| {
                        HarnessError::Protocol("Invalid SDK assistant content".into())
                    })?;
                    for block in blocks {
                        if let Some(text) = block["text"].as_str() {
                            match block["type"].as_str() {
                                Some("text") => {
                                    result.push(AgentEvent::TextDelta { text: text.into() })
                                }
                                Some("reasoning") => {
                                    result.push(AgentEvent::ReasoningDelta { text: text.into() })
                                }
                                _ => {}
                            }
                        }
                    }
                }
                if let Some(usage) = data.get("usage") {
                    if let (Some(input), Some(output)) = (
                        usage["inputTokens"].as_u64(),
                        usage["outputTokens"].as_u64(),
                    ) {
                        let input = input
                            .saturating_add(usage["cacheReadTokens"].as_u64().unwrap_or(0))
                            .saturating_add(usage["cacheWriteTokens"].as_u64().unwrap_or(0));
                        result.push(AgentEvent::Usage {
                            input_tokens: input,
                            output_tokens: output,
                        });
                        result.push(AgentEvent::ContextUsage {
                            tokens: Some(input),
                            window: None,
                        });
                    }
                }
                if let Some(id) = data["message"]["id"].as_str() {
                    result.push(AgentEvent::AssistantMessageCompleted {
                        assistant_message_id: id.into(),
                    });
                }
            }
            "tool/call" => {
                let id = required(data, "callId")?.to_owned();
                let name = required(data, "name")?;
                let arguments = data["arguments"].as_str().unwrap_or("{}");
                let input: Value = serde_json::from_str(arguments)
                    .unwrap_or_else(|_| serde_json::json!({"raw":arguments}));
                let path = input["file_path"].as_str().unwrap_or("").to_owned();
                let call = match name {
                    "bash" | "pwsh" => ToolCall::Exec {
                        command: input["command"].as_str().unwrap_or(arguments).into(),
                    },
                    "read" => ToolCall::ReadFile { path },
                    // dsh's image read takes the same `file_path`; the image
                    // itself rides the tool result, which this arm leaves be.
                    "read_image" => ToolCall::ReadFile { path },
                    "write" => ToolCall::WriteFile {
                        path,
                        content: input["content"].as_str().map(str::to_owned),
                    },
                    "edit" => ToolCall::EditFile {
                        path,
                        old_string: input["old_string"].as_str().map(str::to_owned),
                        new_string: input["new_string"].as_str().map(str::to_owned),
                    },
                    "apply_patch" => ToolCall::ApplyPatch { path: None },
                    "glob" => ToolCall::Glob {
                        pattern: input["pattern"].as_str().unwrap_or_default().into(),
                    },
                    "grep" => ToolCall::Search {
                        pattern: input["pattern"].as_str().unwrap_or_default().into(),
                        path: input["path"].as_str().map(str::to_owned),
                    },
                    "todo_write" => ToolCall::Todo {
                        items: input["todos"]
                            .as_array()
                            .map(|todos| {
                                todos
                                    .iter()
                                    .filter_map(|todo| {
                                        let text = todo["content"].as_str()?;
                                        if text.trim().is_empty() {
                                            return None;
                                        }
                                        let status = todo["status"]
                                            .as_str()
                                            .map(TodoStatus::parse)
                                            .unwrap_or_default();
                                        Some(TodoItem::new(text, status))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    },
                    "web_search" => {
                        let queries = input["queries"]
                            .as_array()
                            .map(|queries| {
                                queries
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(" · ")
                            })
                            .unwrap_or_default();
                        ToolCall::WebSearch {
                            query: if queries.is_empty() {
                                input["query"].as_str().unwrap_or_default().into()
                            } else {
                                queries
                            },
                        }
                    }
                    "web_fetch" => ToolCall::WebFetch {
                        url: input["url"].as_str().unwrap_or_default().into(),
                        prompt: None,
                    },
                    _ if name.starts_with("mcp__") => {
                        let (server, tool) = name
                            .trim_start_matches("mcp__")
                            .split_once("__")
                            .unwrap_or(("unknown", name));
                        ToolCall::Mcp {
                            server: server.into(),
                            tool: tool.into(),
                            input: Some(input),
                        }
                    }
                    _ => ToolCall::Unknown {
                        name: name.into(),
                        input: Some(input),
                    },
                };
                if session == self.session && matches!(name, "subagent" | "subagent_fork") {
                    self.children.launch(id, call);
                } else {
                    result.push(AgentEvent::ToolCall { id, call });
                }
            }
            "tool/result" => {
                let message = &data["message"];
                let id = required(message, "toolCallId")?.to_owned();
                if session == self.session && self.children.launch_result(&id, data, &mut result) {
                    return Ok(vec![]);
                }
                let is_error = message["isError"].as_bool().unwrap_or(false);
                let mut output = message["content"]
                    .as_array()
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|b| b["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                            .chars()
                            .take(32768)
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                let mut diff = None;
                if !is_error && let Some(hunks) = data["meta"]["diffs"].as_array() {
                    for hunk in hunks.iter().take(16).filter_map(tool_diff) {
                        if diff.is_none() {
                            diff = Some(hunk);
                        } else {
                            // The shared tool card has one native diff slot.
                            // Preserve other applied hunks as a bounded text fallback.
                            output.push_str(&format!("\n\n--- {}\n", hunk.path));
                            for (prefix, text) in [
                                ('-', hunk.old_text.as_deref().unwrap_or_default()),
                                ('+', &hunk.new_text),
                            ] {
                                for line in text.lines() {
                                    output.push(prefix);
                                    output.push_str(line);
                                    output.push('\n');
                                }
                            }
                            if output.len() > 32_768 {
                                break;
                            }
                        }
                    }
                }
                let image_payloads = tool_images(&params["zeronImages"]);
                result.push(AgentEvent::ToolResult {
                    id,
                    is_error,
                    output: (!output.is_empty()).then(|| cap_bytes(&output, 32_768).to_owned()),
                    diff,
                    preview_paths: vec![],
                    image_payloads,
                    exit_code: None,
                });
            }
            "turn/end" if data["reason"]["kind"] == "error" => {
                let error = data["reason"]["error"]["message"]
                    .as_str()
                    .unwrap_or("DeepSeek turn failed")
                    .to_owned();
                if session == self.session {
                    self.error = Some(error.clone());
                }
                result.push(AgentEvent::Error { message: error });
            }
            "user/message" if session != self.session => {
                result.extend(subagents::message(data));
            }
            _ => {}
        }
        if session != self.session {
            return Ok(self.children.route(session, result));
        }
        Ok(result)
    }
}

fn cap_bytes(value: &str, limit: usize) -> &str {
    &value[..value.floor_char_boundary(limit)]
}

fn tool_diff(hunk: &Value) -> Option<zeron_proto::ToolDiff> {
    let path = hunk["path"].as_str()?;
    if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
        return None;
    }
    let old = match hunk.get("oldText")? {
        Value::String(text) => Some(text.as_str()),
        Value::Null => None,
        _ => return None,
    };
    let new = hunk["newText"].as_str()?;
    const LIMIT: usize = 32_768;
    Some(zeron_proto::ToolDiff {
        path: path.to_owned(),
        old_text: old.map(|text| cap_bytes(text, LIMIT).to_owned()),
        new_text: cap_bytes(new, LIMIT).to_owned(),
        start_line: None, // SDK contextual hunks do not carry line offsets.
        truncated: old.is_some_and(|text| text.len() > LIMIT) || new.len() > LIMIT,
        total_additions: None,
        total_deletions: None,
    })
}

fn tool_images(value: &Value) -> Vec<zeron_proto::ToolResultImage> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    let mut remaining = (4 * 1024 * 1024usize).div_ceil(3) * 4;
    rows.iter()
        .take(4)
        .filter_map(|row| {
            let name = row["name"].as_str()?;
            let data = row["dataBase64"].as_str()?;
            if name.is_empty()
                || name.len() > 512
                || name.contains(['/', '\\'])
                || name.chars().any(char::is_control)
                || data.is_empty()
                || data.len() > remaining
                || !data
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            {
                return None;
            }
            remaining -= data.len();
            Some(zeron_proto::ToolResultImage {
                name: name.to_owned(),
                data_base64: data.to_owned(),
            })
        })
        .collect()
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str, HarnessError> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HarnessError::Protocol(format!("DeepSeek SDK event lacks {key}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn applied_tool_results_keep_native_media_and_text_fallback() {
        let mut normalizer = Normalizer::new("s".into());
        let result = normalizer
            .notification(&json!({
                "method": "session.event",
                "params": {
                    "sessionId": "s",
                    "zeronImages": [
                        { "name": "asset.png", "dataBase64": "aW1hZ2U=" },
                        { "name": "../unsafe.png", "dataBase64": "aW1hZ2U=" }
                    ],
                    "event": { "seq": 1, "type": "tool/result", "data": {
                        "message": { "toolCallId": "tool", "isError": false, "content": [
                            { "type": "text", "text": "Applied" }
                        ] },
                        "meta": { "diffs": [
                            { "path": "first.rs", "oldText": null, "newText": "pub fn first() {}" },
                            { "path": "second.rs", "oldText": "before", "newText": "after" }
                        ] }
                    } }
                }
            }))
            .unwrap();
        assert!(matches!(&result[..],
            [AgentEvent::ToolResult { id, output: Some(output), diff: Some(diff), image_payloads, .. }]
            if id == "tool" && output.contains("Applied") && output.contains("+after")
                && diff.path == "first.rs" && diff.old_text.is_none()
                && diff.start_line.is_none() && image_payloads.len() == 1
                && image_payloads[0].name == "asset.png"));
    }

    #[test]
    fn committed_stream_preserves_order_and_rejects_duplicates() {
        let mut normalizer = Normalizer::new("root".into());
        let frame = json!({"method":"session.event","params":{"sessionId":"root","event":{"seq":1,"type":"assistant/message","data":{"message":{"id":"message","content":[]},"stream":[{"type":"reasoning-chunks","texts":["think"]},{"type":"text-chunks","texts":["a","b"]}]}}}});
        let events = normalizer.notification(&frame).unwrap();
        assert!(matches!(&events[0], AgentEvent::ReasoningDelta { text } if text == "think"));
        assert!(matches!(&events[1], AgentEvent::TextDelta { text } if text == "a"));
        assert!(matches!(&events[2], AgentEvent::TextDelta { text } if text == "b"));
        assert!(normalizer.notification(&frame).unwrap().is_empty());
    }

    fn tool_call(name: &str, arguments: Value) -> ToolCall {
        let mut normalizer = Normalizer::new("root".into());
        let frame = json!({"method":"session.event","params":{"sessionId":"root","event":{"type":"tool/call","data":{"callId":"call","name":name,"arguments":arguments.to_string()}}}});
        match normalizer.notification(&frame).unwrap().as_slice() {
            [AgentEvent::ToolCall { call, .. }] => call.clone(),
            other => panic!("expected one tool call, got {other:?}"),
        }
    }

    #[test]
    fn web_search_joins_every_query_and_falls_back_to_a_single_one() {
        assert!(matches!(
            tool_call("web_search", json!({"queries":["rust async","tokio select"]})),
            ToolCall::WebSearch { query } if query == "rust async · tokio select"
        ));
        assert!(matches!(
            tool_call("web_search", json!({"query":"rust async"})),
            ToolCall::WebSearch { query } if query == "rust async"
        ));
        assert!(matches!(
            tool_call("web_search", json!({})),
            ToolCall::WebSearch { query } if query.is_empty()
        ));
    }

    #[test]
    fn web_fetch_carries_the_url_without_a_prompt() {
        assert!(matches!(
            tool_call("web_fetch", json!({"url":"https://example.com/docs"})),
            ToolCall::WebFetch { url, prompt: None } if url == "https://example.com/docs"
        ));
    }

    #[test]
    fn glob_carries_the_pattern() {
        assert!(matches!(
            tool_call("glob", json!({"pattern":"**/*.rs"})),
            ToolCall::Glob { pattern } if pattern == "**/*.rs"
        ));
        assert!(matches!(
            tool_call("glob", json!({"pattern":"src/**/*.luau","path":"apps/zgx"})),
            ToolCall::Glob { pattern } if pattern == "src/**/*.luau"
        ));
    }

    #[test]
    fn grep_carries_the_pattern_and_the_path_only_when_supplied() {
        assert!(matches!(
            tool_call("grep", json!({"pattern":"fn main","path":"apps/zgx"})),
            ToolCall::Search { pattern, path: Some(path) }
                if pattern == "fn main" && path == "apps/zgx"
        ));
        assert!(matches!(
            tool_call("grep", json!({"pattern":"fn main","include":"*.rs"})),
            ToolCall::Search { pattern, path: None } if pattern == "fn main"
        ));
    }

    #[test]
    fn todo_write_carries_the_list_in_order_and_clears_it_when_empty() {
        let call = tool_call(
            "todo_write",
            json!({"todos":[
                {"content":"write the arm","status":"pending"},
                {"content":"test it","status":"in_progress"},
                {"content":"ship it","status":"completed"},
            ]}),
        );
        let items = match call {
            ToolCall::Todo { items } => items,
            other => panic!("expected a todo call, got {other:?}"),
        };
        assert_eq!(
            items
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["write the arm", "test it", "ship it"]
        );
        assert_eq!(items[0].status(), TodoStatus::Pending);
        assert_eq!(items[1].status(), TodoStatus::InProgress);
        assert_eq!(items[2].status(), TodoStatus::Completed);

        // dsh sends the whole list on every call: an empty one clears the
        // panel, so it must be a Todo call with no items, not `Unknown`.
        let items = match tool_call("todo_write", json!({"todos":[]})) {
            ToolCall::Todo { items } => items,
            other => panic!("expected a todo call, got {other:?}"),
        };
        assert!(items.is_empty());

        // An entry with no `content` — or only blanks — is skipped; the rest
        // stay visible, so one bad row cannot blank the panel.
        let items = match tool_call(
            "todo_write",
            json!({"todos":[
                {"content":"still here","status":"pending"},
                {"status":"completed"},
                {"content":"   ","status":"completed"}
            ]}),
        ) {
            ToolCall::Todo { items } => items,
            other => panic!("expected a todo call, got {other:?}"),
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "still here");
        assert_eq!(items[0].status(), TodoStatus::Pending);
    }

    #[test]
    fn read_image_reads_as_a_file_read() {
        let call = tool_call("read_image", json!({"file_path":"assets/screenshot.png"}));
        match call {
            ToolCall::ReadFile { path } => assert_eq!(path, "assets/screenshot.png"),
            other => panic!("expected a file read, got {other:?}"),
        }
    }

    #[test]
    fn malformed_consumed_event_fails_instead_of_reporting_success() {
        let mut normalizer = Normalizer::new("root".into());
        assert!(normalizer.notification(&json!({"method":"session.event","params":{"sessionId":"root","event":{"type":"tool/call","data":{}}}})).is_err());
    }
}
