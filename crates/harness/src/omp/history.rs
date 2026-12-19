//! Bounded display projection of OMP 19.8.3's flat get_entries response.
//! Never pass provider tool results, journal paths, or protocol payloads to the UI.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MAX_ENTRIES: usize = 8_192;
const MAX_ROWS: usize = 200;

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|v| {
        !v.is_empty() && v.len() <= 128
            && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn eligible(entry: &Value) -> Option<&str> {
    if entry["type"] != "message" {
        return None;
    }
    entry["message"]["role"]
        .as_str()
        .filter(|role| matches!(*role, "user" | "assistant"))
}

fn excerpt(message: &Value) -> String {
    let line = message["content"].as_str().or_else(|| {
        message["content"].as_array()?.iter().take(16).find_map(|part| {
            (part["type"] == "text").then(|| part["text"].as_str()).flatten()
        })
    });
    line.unwrap_or_default()
        .chars()
        .take(180)
        .map(|c| if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(super) fn project(response: &Value) -> Result<Value, &'static str> {
    let entries = response["entries"].as_array().ok_or("Oh My Pi did not return a conversation history")?;
    if entries.len() > MAX_ENTRIES {
        return Err("This conversation is too large to display in Zeron's history browser");
    }
    let mut by_id = HashMap::with_capacity(entries.len());
    let mut anchors = HashMap::with_capacity(entries.len());
    let mut visible = Vec::new();
    for entry in entries {
        let entry_id = id(&entry["id"]).ok_or("Oh My Pi returned an invalid history entry")?;
        if by_id.insert(entry_id, entry).is_some() {
            return Err("Oh My Pi returned duplicate history entries");
        }
        let parent = id(&entry["parentId"]);
        let previous = parent.and_then(|p| anchors.get(p).copied().flatten());
        if let Some(role) = eligible(entry) {
            visible.push((entry_id, previous, role, entry));
            anchors.insert(entry_id, Some(entry_id));
        } else {
            anchors.insert(entry_id, previous);
        }
    }
    let leaf = id(&response["leafId"]);
    let mut active = HashSet::new();
    let mut current = leaf;
    while let Some(entry_id) = current {
        if !active.insert(entry_id) {
            return Err("Oh My Pi returned inconsistent conversation history");
        }
        let entry = by_id.get(entry_id).ok_or("Oh My Pi returned an unknown active entry")?;
        current = id(&entry["parentId"]);
    }
    let omitted = visible.len().saturating_sub(MAX_ROWS);
    let displayed: HashSet<_> = visible.iter().skip(omitted).map(|row| row.0).collect();
    let rows: Vec<_> = visible.into_iter().skip(omitted).map(|(entry_id, parent, role, entry)| {
        json!({
            "id":entry_id,
            "parentId":parent.filter(|v| displayed.contains(v)),
            "active":active.contains(entry_id),
            "role":role,
            "text":excerpt(&entry["message"]),
        })
    }).collect();
    Ok(json!({"entries":rows,"omitted":omitted}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_branches_and_only_safe_user_and_assistant_excerpts() {
        let a = json!({"leafId":"b","entries":[
            {"id":"r","type":"message","message":{"role":"user","content":"hello"}},
            {"id":"t","type":"message","parentId":"r","message":{"role":"toolResult","content":"not visible"}},
            {"id":"a","type":"message","parentId":"t","message":{"role":"assistant","content":[{"type":"thinking","text":"not visible"},{"type":"text","text":"first path"}]}},
            {"id":"b","type":"message","parentId":"r","message":{"role":"assistant","content":"second path"}},
        ]});
        let tree = project(&a).unwrap();
        assert_eq!(tree["entries"][1]["parentId"], "r");
        assert_eq!(tree["entries"][1]["active"], false);
        assert_eq!(tree["entries"][2]["active"], true);
        assert!(!tree.to_string().contains("not visible"));
    }

    #[test]
    fn caps_the_display_and_rejects_cycles() {
        let entries: Vec<_> = (0..201).map(|i| json!({
            "id":i.to_string(),"type":"message",
            "message":{"role":"user","content":"x".repeat(400)}
        })).collect();
        let tree = project(&json!({"entries":entries,"leafId":"200"})).unwrap();
        assert_eq!(tree["omitted"],1);
        assert_eq!(tree["entries"][0]["text"].as_str().unwrap().len(),180);
        assert!(project(&json!({"leafId":"a","entries":[{"id":"a","parentId":"a"}]})).is_err());
    }
}
