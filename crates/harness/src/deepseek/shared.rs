//! Local, machine-owned opt-in. Never accept a home path or a credential
//! from a chat request; the runtime checks the route against its live catalog.
use super::*;
use zeron_proto::ModelProvider;

fn marker() -> PathBuf {
    data_root().join("deepseek-shared-profile")
}

pub fn shared_enabled() -> bool {
    std::fs::read(marker()).is_ok_and(|bytes| bytes == b"enabled\n")
}

pub fn set_shared_enabled(enabled: bool) -> std::io::Result<()> {
    if enabled {
        std::fs::create_dir_all(data_root())?;
        std::fs::write(marker(), b"enabled\n")
    } else {
        match std::fs::remove_file(marker()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn local_home() -> Option<PathBuf> {
    let path = std::env::var_os("DSH_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| PathBuf::from(p).join(".dsh"))
        })?;
    (path.is_absolute() && path.is_dir()).then_some(path)
}

pub(super) fn stamp(request: &mut RunRequest) -> Result<(), HarnessError> {
    let Some(route) = request
        .model
        .as_deref()
        .and_then(|s| s.strip_prefix("shared:"))
    else {
        return Ok(());
    };
    if !shared_enabled()
        || request.env.contains_key("ZERON_DEEPSEEK_PROVIDER")
        || request.env.contains_key("ZERON_DEEPSEEK_HOME")
    {
        return Err(HarnessError::Protocol(
            "Enable the local DeepSeek profile on this host or choose a managed model".into(),
        ));
    }
    let (provider, model) = route
        .split_once('/')
        .filter(|(p, _)| *p != DEFAULT_PROVIDER)
        .ok_or_else(|| HarnessError::Protocol("Invalid local DeepSeek route".into()))?;
    let home = local_home().ok_or_else(|| {
        HarnessError::NotSignedIn(
            "Open DeepSeek Harness to configure your local profile first".into(),
        )
    })?;
    request.env.insert(
        "ZERON_DEEPSEEK_HOME".into(),
        home.to_string_lossy().into_owned(),
    );
    request
        .env
        .insert("ZERON_DEEPSEEK_PROVIDER".into(), provider.into());
    request
        .env
        .insert("ZERON_DEEPSEEK_SHARED_HOME".into(), "1".into());
    request
        .env
        .insert("ZERON_DEEPSEEK_LOCAL_PROFILE".into(), "1".into());
    request.model = Some(model.into());
    Ok(())
}

pub(super) fn fingerprint(hash: &mut Sha256) {
    hash.update([u8::from(shared_enabled())]);
    if shared_enabled()
        && let Some(home) = local_home()
    {
        hash.update(home.as_os_str().as_encoded_bytes());
        for profile in ["web", "desktop", "sdk"] {
            for file in ["cordis.patch.yml", "package.json"] {
                if let Ok(meta) = home.join("profiles").join(profile).join(file).metadata() {
                    hash.update(format!("{:?}:{}", meta.modified().ok(), meta.len()));
                }
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct Row {
    provider: String,
    name: String,
    model: String,
    label: String,
    #[serde(default, rename = "reasoningEfforts")]
    reasoning_efforts: Vec<String>,
}

impl Row {
    fn reasoning_levels(&self) -> Vec<ReasoningLevel> {
        self.reasoning_efforts
            .iter()
            .filter_map(|id| match id.as_str() {
                "minimal" => Some(ReasoningLevel::Minimal),
                "low" => Some(ReasoningLevel::Low),
                "medium" => Some(ReasoningLevel::Medium),
                "high" => Some(ReasoningLevel::High),
                "xhigh" => Some(ReasoningLevel::XHigh),
                "max" => Some(ReasoningLevel::Max),
                _ => None,
            })
            .collect()
    }
}

pub(super) async fn discover(root: &Path) -> Option<Vec<Model>> {
    if !shared_enabled() || !sdk_installed(root) {
        return None;
    }
    let home = local_home()?;
    let node = node()?;
    let config = json!({"type":"start","localProfile":true,"sharedHome":true,"catalogOnly":true,
        "dshHome":home,"cwd":home,"sessionId":"zeron-discovery","model":DEFAULT_MODEL,
        "access":"supervised","sandbox":"workspace-write","policySource": POLICY,
        "environmentSource":ENVIRONMENT,"carrierSource":CARRIER});
    let mut cmd = Command::new(&node);
    cmd.arg("--input-type=module")
        .arg("-e")
        .arg(SHIM)
        .arg(root)
        .current_dir(&home)
        .env_clear()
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
    let output = tokio::time::timeout(Duration::from_secs(25), async move {
        let mut input = child.stdin.take()?;
        input
            .write_all(format!("{config}\n").as_bytes())
            .await
            .ok()?;
        drop(input);
        child.wait_with_output().await.ok()
    })
    .await
    .ok()??;
    if !output.status.success() || !shared_enabled() {
        return None;
    }
    let frame: Value = serde_json::from_slice(&output.stdout).ok()?;
    if frame["type"] != "catalog" {
        return None;
    }
    let rows: Vec<Row> = serde_json::from_value(frame["rows"].clone()).ok()?;
    Some(
        rows.into_iter()
            .map(|row| {
                let reasoning_levels = row.reasoning_levels();
                Model {
                    id: format!("shared:{}/{}", row.provider, row.model),
                    label: row.label,
                    description: None,
                    provider: Some(ModelProvider {
                        id: row.provider,
                        name: row.name,
                    }),
                    reasoning_levels,
                    options: options::catalog(),
                    default: false,
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_model_choices_only_accept_exact_known_efforts() {
        let row: Row = serde_json::from_value(json!({
            "provider": "local", "name": "Local", "model": "route", "label": "Route",
            "reasoningEfforts": ["minimal", "off", "low", "alternate", "xhigh", "max"],
        }))
        .unwrap();
        assert_eq!(
            row.reasoning_levels(),
            [
                ReasoningLevel::Minimal,
                ReasoningLevel::Low,
                ReasoningLevel::XHigh,
                ReasoningLevel::Max,
            ],
        );
        let base: Row = serde_json::from_value(json!({
            "provider": "local", "name": "Local", "model": "plain", "label": "Plain",
        }))
        .unwrap();
        assert!(base.reasoning_levels().is_empty());
    }
}
