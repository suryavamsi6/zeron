//! Both the SDK start frame and the reuse decision need the same effective
//! settings. An invalid value must never slip through via a warm runtime.
use super::{HarnessError, ModelOption, ModelOptionChoice, RunRequest, Value, web_search_option};
use zeron_proto::DEEPSEEK_OUTPUT_PRESETS;

pub(super) fn catalog() -> Vec<ModelOption> {
    vec![
        web_search_option(),
        ModelOption {
            id: "agentTeams".into(),
            label: "Agent Teams (next message)".into(),
            choices: [
                ("saved", "Use saved mode (off for new chats)"),
                ("on", "On"),
                ("off", "Off"),
            ].into_iter().map(|(id, label)| ModelOptionChoice {
                id: id.into(), label: label.into(),
            }).collect(),
            default_choice: "saved".into(),
        },
        ModelOption {
            id: "maxTokens".into(),
            label: "Max output tokens".into(),
            choices: DEEPSEEK_OUTPUT_PRESETS
                .iter()
                .map(|&(id, label)| ModelOptionChoice {
                    id: id.into(),
                    label: label.into(),
                })
                .collect(),
            default_choice: "default".into(),
        },
    ]
}

#[derive(PartialEq)]
pub(super) struct Effective<'a> {
    pub max_tokens: Option<u64>,
    pub web_search: bool,
    pub agent_teams: Option<bool>,
    pub system_prompt: Option<&'a str>,
}

pub(super) fn effective(request: &RunRequest) -> Result<Effective<'_>, HarnessError> {
    let mut options = Effective {
        max_tokens: None,
        web_search: true,
        agent_teams: None,
        system_prompt: request
            .system_instructions
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    };
    for (key, value) in &request.model_options {
        match key.as_str() {
            "maxTokens" => options.max_tokens = limit(value)?,
            "agentTeams" => options.agent_teams = match value.as_str() {
                Some("saved") => None,
                Some("on") => Some(true),
                Some("off") => Some(false),
                _ => return Err(HarnessError::Protocol("agentTeams must be saved, on, or off".into())),
            },
            "webSearch" => {
                options.web_search = match value.as_str() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err(HarnessError::Protocol("webSearch must be on or off".into())),
                }
            }
            _ => {
                return Err(HarnessError::Protocol(
                    "Unsupported DeepSeek model option".into(),
                ));
            }
        }
    }
    Ok(options)
}

fn limit(value: &Value) -> Result<Option<u64>, HarnessError> {
    let tokens = match value {
        Value::String(id) if id == "default" => return Ok(None),
        Value::String(id) if DEEPSEEK_OUTPUT_PRESETS.iter().any(|(key, _)| *key == id) => {
            id.parse().ok()
        }
        // Older API clients can supply a numeric limit outside the UI presets.
        _ => value.as_u64(),
    };
    tokens
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        .map(Some)
        .ok_or_else(|| {
            HarnessError::Protocol(
                "maxTokens must be a listed preset or a positive safe integer".into(),
            )
        })
}

pub(super) fn same(live: &RunRequest, next: &RunRequest) -> bool {
    matches!((effective(live), effective(next)), (Ok(a), Ok(b)) if a == b)
}
