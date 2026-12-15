use super::*;

const SLASH: &str = include_str!("slash.mjs");

pub(super) fn source() -> &'static str {
    SLASH
}

pub(super) async fn discover(root: &Path, cwd: &Path) -> Option<Vec<SlashCommand>> {
    if !sdk_installed(root) {
        return None;
    }
    // Discovery never needs the user's provider credentials or writes to a
    // real conversation. The temporary SDK session only lists descriptors.
    let home = tempfile::tempdir().ok()?;
    let node = node()?;
    let config = json!({
        "type":"start", "commandsOnly":true, "dshHome":home.path(), "cwd":cwd,
        "sessionId":uuid::Uuid::new_v4().to_string(), "model":DEFAULT_MODEL,
        "access":"supervised", "sandbox":"read-only", "policySource":POLICY,
        "environmentSource":ENVIRONMENT, "carrierSource":CARRIER,
        "controlSource":include_str!("control.mjs"),
        "childControlSource":include_str!("child_control.mjs"),
        "slashSource":SLASH,
    });
    let mut cmd = Command::new(&node);
    cmd.arg("--input-type=module")
        .arg("-e")
        .arg(SHIM)
        .arg(root)
        .env_clear()
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for (key, value) in base_environment() {
        if !key.to_string_lossy().starts_with("DEEPSEEK_") {
            cmd.env(key, value);
        }
    }
    crate::compose_child_path(&mut cmd, &node);
    let mut child = cmd.spawn().ok()?;
    let output = tokio::time::timeout(Duration::from_secs(18), async move {
        let mut stdin = child.stdin.take()?;
        stdin
            .write_all(format!("{config}\n").as_bytes())
            .await
            .ok()?;
        drop(stdin);
        child.wait_with_output().await.ok()
    })
    .await
    .ok()??;
    if !output.status.success() {
        return None;
    }
    let output: Value = serde_json::from_slice(&output.stdout).ok()?;
    if output["type"] != "commands" {
        return None;
    }
    serde_json::from_value(output["rows"].clone()).ok()
}
