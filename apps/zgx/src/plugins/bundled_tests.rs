//! The static Orchestrators UI is gated by the authenticated built-in
//! account switch. No plugin receives an app-VM override capability.
use super::Item;
use serde_json::json;
use std::path::Path;

fn row(root: &Path) -> Item {
    let dir = root.join("plugins-builtin/orchestrators");
    let snap = root.join("snapshot/orchestrators");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&snap).unwrap();
    std::fs::write(dir.join("zeron-plugin.json"), r#"{"id":"orchestrators","switch":{"default":"off","scope":"account"}}"#).unwrap();
    std::fs::write(snap.join("init.luau"), "return nil").unwrap();
    Item { json: json!({
        "id": "orchestrators", "status": "on", "scope": "account",
        "builtin": true, "author": {"kind":"zeron"}, "dir": dir,
        "snapshot": snap, "entry": "init.luau",
    }) }
}
#[test]
fn only_the_verified_account_builtin_activates_orchestrators_and_uses_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let item = row(temp.path());
    let builtin = temp.path().join("plugins-builtin");
    let p = item.plugin_with(&builtin).unwrap();
    assert_eq!(p.entry, temp.path().join("snapshot/orchestrators/init.luau"));
    assert_eq!(item.bundled(&builtin).unwrap().dir, builtin.join("orchestrators").canonicalize().unwrap());

    for (key, bad) in [
        ("status", json!("off")), ("scope", json!("device")),
        ("builtin", json!(false)), ("author", json!({"kind":"you"})),
        ("dir", json!(temp.path().join("snapshot/orchestrators"))),
        ("snapshot", serde_json::Value::Null),
    ] {
        let mut fake = item.clone();
        fake.json[key] = bad;
        assert!(fake.plugin_with(&builtin).is_none(), "accepted {key}");
    }
    std::fs::write(builtin.join("orchestrators/zeron-plugin.json"), r#"{"id":"other"}"#).unwrap();
    assert!(item.plugin_with(&builtin).is_none());
}
#[test]
fn normal_plugins_keep_the_upstream_snapshot_path() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = temp.path().join("plugins-builtin");
    let mut item = row(temp.path());
    item.json["id"] = json!("ordinary");
    item.json["builtin"] = json!(false);
    item.json["author"] = json!({"kind":"you"});
    assert_eq!(item.plugin_with(&builtin).unwrap().entry, temp.path().join("snapshot/orchestrators/init.luau"));
}
