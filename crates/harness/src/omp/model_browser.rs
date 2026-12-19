//! Read-only live projection of OMP 19.8.3 get_model_picker. Never forward
//! raw session state, provider configuration or the quick-role cycle pointer.
use crate::{OmpModelBrowserMode, OmpModelBrowserRequest, pi::rpc::Client};
use serde_json::{Value, json};
use tokio::time::{Duration, Instant};

const LIMIT: usize = 32;
const UNAVAILABLE: &str = "Oh My Pi's live model list is unavailable";
const CHANGED: &str = "The live Oh My Pi conversation changed; open the model list again";

#[derive(Debug, PartialEq, Eq)]
struct State {
    model: Option<(String, String)>,
    effort: Option<String>,
    messages: u64,
    tokens: Option<u64>,
}

fn plain(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.trim().is_empty()
            && s.len() <= max
            && !s.chars().any(|c| {
                c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
            })
    })
}

fn effort(v: &Value) -> Option<&str> {
    v.as_str().filter(|level| {
        matches!(
            *level,
            "inherit"
                | "off"
                | "auto"
                | "minimal"
                | "low"
                | "medium"
                | "high"
                | "xhigh"
                | "max"
                | "persistent"
        )
    })
}

fn state(v: &Value, native: &str) -> Option<State> {
    if native.is_empty()
        || v["sessionId"].as_str() != Some(native)
        || v["isSettled"] != true
        || v["isStreaming"] != false
        || v["isCompacting"] != false
        || v["queuedMessageCount"].as_u64() != Some(0)
        || v["hasPendingAsyncWork"] != false
    {
        return None;
    }
    let model = if v["model"].is_null() {
        None
    } else {
        Some((
            plain(&v["model"]["provider"], 128)?.to_owned(),
            plain(&v["model"]["id"], 512)?.to_owned(),
        ))
    };
    Some(State {
        model,
        effort: effort(&v["configuredThinkingLevel"]).map(str::to_owned),
        messages: v["messageCount"].as_u64()?,
        tokens: v["contextUsage"]["tokens"].as_u64(),
    })
}

fn project(data: &Value, mode: OmpModelBrowserMode) -> Option<Value> {
    let rows = data["rows"].as_array()?;
    let recent = data["recent"].as_u64()?;
    let total = data["total"].as_u64()?;
    if rows.len() > LIMIT
        || recent > rows.len() as u64
        || total < rows.len() as u64
        || total > 1_000_000
        || (mode == OmpModelBrowserMode::Roles && recent != 0)
    {
        return None;
    }
    let mut shown = vec![];
    for row in rows {
        let role = match mode {
            OmpModelBrowserMode::Recent if row["role"].is_null() => None,
            OmpModelBrowserMode::Recent => return None,
            OmpModelBrowserMode::Roles => Some(plain(&row["role"], 128)?),
        };
        let mut roles = vec![];
        if let Some(items) = row["roles"].as_array() {
            for tag in items.iter().take(12) {
                roles.push(plain(&tag["label"], 128)?);
            }
        }
        shown.push(json!({
            "provider": plain(&row["provider"], 128)?,
            "id": plain(&row["id"], 512)?,
            "name": plain(&row["name"], 256)?,
            "role": role,
            "labels": roles,
            "roleEffort": role.and_then(|_| effort(&row["thinkingLevel"])),
        }));
    }
    Some(json!({"rows":shown,"recent":recent,"total":total}))
}

enum Stage {
    Before,
    Picker(State),
    After(State, Value),
}

pub(super) struct Pending {
    pub id: String,
    pub deadline: Instant,
    native: String,
    request: OmpModelBrowserRequest,
    stage: Stage,
}

impl Pending {
    pub fn start(client: &Client, request: OmpModelBrowserRequest, native: &str) -> Option<Self> {
        if request.reply.is_closed() {
            return None;
        }
        let id = match client.request(json!({"type":"get_state"})) {
            Ok(id) => id,
            Err(_) => {
                let _ = request.reply.send(Err(UNAVAILABLE.into()));
                return None;
            }
        };
        Some(Self {
            id,
            deadline: Instant::now() + Duration::from_secs(8),
            native: native.into(),
            request,
            stage: Stage::Before,
        })
    }

    pub fn reject(self, message: &str) {
        let _ = self.request.reply.send(Err(message.to_owned()));
    }

    pub fn step(self, client: &Client, frame: &Value, native: &str, parked: bool) -> Option<Self> {
        if self.request.reply.is_closed() {
            return None;
        }
        if self.deadline <= Instant::now() {
            self.reject(UNAVAILABLE);
            return None;
        }
        if !parked || self.native != native {
            self.reject(CHANGED);
            return None;
        }
        let command = if matches!(self.stage, Stage::Picker(_)) {
            "get_model_picker"
        } else {
            "get_state"
        };
        if frame["command"] != command || frame["success"] != true {
            self.reject(UNAVAILABLE);
            return None;
        }
        let Self {
            deadline,
            native,
            request,
            stage,
            ..
        } = self;
        let data = &frame["data"];
        let (payload, stage) = match stage {
            Stage::Before => match state(data, &native) {
                Some(before) => (
                    json!({"type":"get_model_picker","limit":LIMIT,
                        "query": if request.mode == OmpModelBrowserMode::Roles { "@" } else { "" }}),
                    Stage::Picker(before),
                ),
                None => {
                    let _ = request.reply.send(Err(CHANGED.into()));
                    return None;
                }
            },
            Stage::Picker(before) => match project(data, request.mode) {
                Some(view) => (json!({"type":"get_state"}), Stage::After(before, view)),
                None => {
                    let _ = request.reply.send(Err(UNAVAILABLE.into()));
                    return None;
                }
            },
            Stage::After(before, view) => {
                let result = if state(data, &native).as_ref() == Some(&before) {
                    Ok(view)
                } else {
                    Err(CHANGED.into())
                };
                let _ = request.reply.send(result);
                return None;
            }
        };
        match client.request(payload) {
            Ok(id) => Some(Self {
                id,
                deadline,
                native,
                request,
                stage,
            }),
            Err(_) => {
                let _ = request.reply.send(Err(UNAVAILABLE.into()));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_keeps_order_and_omits_cycle_pointer_and_credentials() {
        let data = json!({"recent":0,"total":2,"rows":[
            {"provider":"mock","id":"x","name":"First","role":"fast","current":true,"thinkingLevel":"off","auth":"private"},
            {"provider":"mock","id":"x","name":"Same model","role":"review","thinkingLevel":"auto"}
        ]});
        let result = project(&data, OmpModelBrowserMode::Roles).unwrap();
        assert_eq!(result["rows"][0]["role"], "fast");
        assert_eq!(result["rows"][0]["roleEffort"], "off");
        assert_eq!(result["rows"][1]["role"], "review");
        assert_eq!(result["rows"][1]["roleEffort"], "auto");
        assert!(!result.to_string().contains("private"));
        assert!(!result.to_string().contains("current"));
        assert!(project(&data, OmpModelBrowserMode::Recent).is_none());
        let bad = json!({"recent":3,"total":1,"rows":[]});
        assert!(project(&bad, OmpModelBrowserMode::Recent).is_none());
    }
}
