mod normalize;
mod options;
mod slash;
mod questions;
mod shared;
pub use shared::{set_shared_enabled, shared_enabled};
const CARRIER: &str = include_str!("carrier.mjs");

use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, sync::mpsc};
use zeron_proto::{
    AccessMode, AgentEvent, DoneStatus, HarnessId, Model, ModelOption, ModelOptionChoice,
    ReasoningLevel, RunRequest, SandboxLevel, SlashCommand, SteeringMode,
};

use crate::{
    Harness, HarnessError, ModelCatalog, ModelContext, NativeChildOperation, NativeChildRequest,
    RunControls,
    process::{Command, Stdio},
};

pub const SDK_VERSION: &str = "0.2.2-rc.3";
pub const DEFAULT_MODEL: &str = "deepseek-flash";
/// The provider route a run takes when the host names none: DSH's own
/// API-key route, which is the one this build has always run.
pub const DEFAULT_PROVIDER: &str = "deepseek-official";
const SHIM: &str = include_str!("shim.mjs");
const CONTROL: &str = include_str!("control.mjs");
const CHILD_CONTROL: &str = include_str!("child_control.mjs");
const TEAM_CONTROL: &str = include_str!("team_control.mjs");
const POLICY: &str = include_str!("policy.mjs");
const ENVIRONMENT: &str = include_str!("environment.mjs");
pub(crate) const PACKAGE_JSON: &str = include_str!("package.json");
pub(crate) const PACKAGE_LOCK_JSON: &str = include_str!("package-lock.json");
pub const EFFORTS: &[ReasoningLevel] = &[
    ReasoningLevel::Minimal,
    ReasoningLevel::Low,
    ReasoningLevel::High,
    ReasoningLevel::Max,
];

/// DSH's finish reason at the shared status seam. `max-tokens` is a clean
/// process ending with an incomplete answer, neither a successful full reply
/// nor an error.
fn done_status(reason: &str) -> DoneStatus {
    match reason {
        "completed" => DoneStatus::Completed,
        "max-tokens" => DoneStatus::Errored,
        "aborted" => DoneStatus::Interrupted,
        _ => DoneStatus::Errored,
    }
}

pub struct DeepSeekHarness {
    sdk_root: PathBuf,
    home: PathBuf,
    #[cfg(test)]
    test_runtime: Option<PathBuf>,
}

pub(crate) fn data_root() -> PathBuf {
    if let Some(root) = std::env::var_os("ZERON_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(root);
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(crate::executable::home_or_current_dir)
            .join("Zeron DSH");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::executable::home_or_current_dir().join(".local/share"))
        .join("zeron")
}

pub(crate) fn configured_home() -> PathBuf {
    configured_path("ZERON_DEEPSEEK_HOME", data_root().join("deepseek"))
}

fn configured_path(name: &str, fallback: PathBuf) -> PathBuf {
    let path = std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or(fallback);
    std::path::absolute(&path).unwrap_or(path)
}

pub(crate) fn node() -> Option<PathBuf> {
    let (dir, version) = crate::newest_node_dir()?;
    (version >= (24, 9, 0)).then(|| dir.join(if cfg!(windows) { "node.exe" } else { "node" }))
}

pub(crate) fn sdk_installed(root: &Path) -> bool {
    ["dsh-sdk-client", "dsh", "dsh-sdk-protocol"]
        .into_iter()
        .all(|package| {
            let dir = root.join("node_modules/@deepseek-ai").join(package);
            let manifest = std::fs::read(dir.join("package.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            manifest.is_some_and(|v| v["version"] == SDK_VERSION)
                && dir
                    .join(if package == "dsh" {
                        "lib/bin.js"
                    } else {
                        "lib/index.js"
                    })
                    .is_file()
        })
}

/// The chat's "Web search" switch: dsh's `web_search` tool is on unless the
/// chat turns it off for a run (`modelOptions.webSearch`).
fn web_search_option() -> ModelOption {
    ModelOption {
        id: "webSearch".into(),
        label: "Web search".into(),
        choices: [("on", "On"), ("off", "Off")]
            .into_iter()
            .map(|(id, label)| ModelOptionChoice {
                id: id.into(),
                label: label.into(),
            })
            .collect(),
        default_choice: "on".into(),
    }
}

pub fn static_models() -> Vec<Model> {
    [
        (DEFAULT_MODEL, "DeepSeek V4.1 Flash"),
        ("deepseek-v4-pro", "DeepSeek V4 Pro"),
    ]
    .into_iter()
    .map(|(id, label)| Model {
        id: id.into(),
        label: label.into(),
        description: None,
        provider: None,
        reasoning_levels: EFFORTS.to_vec(),
        options: options::catalog(),
        default: id == DEFAULT_MODEL,
    })
    .collect()
}

impl DeepSeekHarness {
    pub fn new() -> Self {
        Self {
            sdk_root: configured_path(
                "ZERON_DEEPSEEK_SDK_DIR",
                data_root().join("deepseek-sdk").join(SDK_VERSION),
            ),
            home: configured_home(),
            #[cfg(test)]
            test_runtime: None,
        }
    }

    pub fn discover() -> Self {
        Self::new()
    }

    /// Where the pinned SDK lives, as the gateway service is started from it.
    pub fn sdk_root(&self) -> &Path {
        &self.sdk_root
    }

    /// The harness home: one store of settings and credentials for this
    /// device, read by every session and by the service that configures them.
    pub fn home(&self) -> &Path {
        &self.home
    }
}

impl Default for DeepSeekHarness {
    fn default() -> Self {
        Self::new()
    }
}

fn base_environment() -> BTreeMap<OsString, OsString> {
    let allowed = |key: &str| {
        matches!(
            key,
            "PATH"
                | "HOME"
                | "USERPROFILE"
                | "LOCALAPPDATA"
                | "APPDATA"
                | "SystemRoot"
                | "SYSTEMROOT"
                | "WINDIR"
                | "COMSPEC"
                | "PATHEXT"
                | "TMPDIR"
                | "TMP"
                | "TEMP"
                | "LANG"
                | "TZ"
                | "SHELL"
                | "SSL_CERT_FILE"
                | "SSL_CERT_DIR"
                | "NODE_EXTRA_CA_CERTS"
                | "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
                | "http_proxy"
                | "https_proxy"
                | "all_proxy"
                | "no_proxy"
                | "DEEPSEEK_API_KEY"
                | "DEEPSEEK_BASE_URL"
        ) || key.starts_with("LC_")
    };
    std::env::vars_os()
        .filter(|(key, _)| allowed(&key.to_string_lossy()))
        .collect()
}

fn launch_environment(request: &RunRequest) -> Result<BTreeMap<OsString, OsString>, HarnessError> {
    let mut env = base_environment();
    for (key, value) in &request.env {
        if matches!(
            key.as_str(),
            "DEEPSEEK_API_KEY"
                | "DEEPSEEK_BASE_URL"
                | "GH_TOKEN"
                | "ZERON_ORIGIN"
                | "ZERON_RUN_FILE"
        ) {
            env.insert(key.into(), value.into());
        }
    }
    if let Some(count) = request.env.get("GIT_CONFIG_COUNT") {
        let count = count
            .parse::<usize>()
            .ok()
            .filter(|count| *count <= 64)
            .ok_or_else(|| {
                HarnessError::Protocol("Invalid trusted Git configuration count".into())
            })?;
        env.insert("GIT_CONFIG_COUNT".into(), count.to_string().into());
        for index in 0..count {
            for part in ["KEY", "VALUE"] {
                let key = format!("GIT_CONFIG_{part}_{index}");
                let value = request.env.get(&key).ok_or_else(|| {
                    HarnessError::Protocol("Incomplete trusted Git configuration".into())
                })?;
                env.insert(key.into(), value.into());
            }
        }
    }
    if request.env.contains_key("ZERON_DEEPSEEK_LOCAL_PROFILE") {
        env.remove(std::ffi::OsStr::new("DEEPSEEK_API_KEY"));
        env.remove(std::ffi::OsStr::new("DEEPSEEK_BASE_URL"));
    }
    Ok(env)
}

fn configuration(request: &RunRequest, home: &Path, session: &str) -> Result<Value, HarnessError> {
    let home = request
        .env
        .get("ZERON_DEEPSEEK_HOME")
        .map(Path::new)
        .unwrap_or(home);
    if !home.is_absolute() || home.as_os_str().is_empty() {
        return Err(HarnessError::Protocol(
            "The host must select an absolute DeepSeek home".into(),
        ));
    }
    // The host decides whether this run reads Zeron's own credential store or
    // a fenced per-run file, and which provider route it runs on. Both are
    // host-stamped (`RunRequest::env` never rides the wire), so a sender can
    // neither widen a run's credentials nor pick a route the host did not.
    let shared_home = request
        .env
        .get("ZERON_DEEPSEEK_SHARED_HOME")
        .is_some_and(|value| value == "1");
    let provider = request
        .env
        .get("ZERON_DEEPSEEK_PROVIDER")
        .map(String::as_str)
        .unwrap_or(DEFAULT_PROVIDER);
    if provider.is_empty()
        || provider.len() > 64
        || !provider
            .bytes()
            .enumerate()
            .all(|(at, b)| b.is_ascii_lowercase() || b.is_ascii_digit() || (b == b'-' && at > 0))
    {
        return Err(HarnessError::Protocol(
            "Invalid DeepSeek provider route".into(),
        ));
    }
    let model = request.model.as_deref().unwrap_or(DEFAULT_MODEL);
    if provider == DEFAULT_PROVIDER {
        if ![DEFAULT_MODEL, "deepseek-v4-pro"].contains(&model) {
            return Err(HarnessError::Protocol(
                "Only official deepseek-flash and deepseek-v4-pro models are supported".into(),
            ));
        }
    } else if model.is_empty()
        || model.len() > 128
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
    {
        // Any other route's models are the store's to name; DSH resolves them
        // and reports an unknown one itself.
        return Err(HarnessError::Protocol(
            "Invalid model for this provider route".into(),
        ));
    }
    if session.is_empty()
        || session.len() > 256
        || !session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(HarnessError::Protocol(
            "Invalid DeepSeek session identity".into(),
        ));
    }
    // The pinned official adapter calls its lowest setting "off". Zeron's
    // pickers use Minimal for that slot. Host-selected gateway routes retain
    // their own effort names and validation.
    let official = provider == DEFAULT_PROVIDER;
    let effort = match request.reasoning {
        None => None,
        Some(ReasoningLevel::Minimal) => Some(if official { "off" } else { "minimal" }),
        Some(ReasoningLevel::Low) => Some("low"),
        Some(ReasoningLevel::Medium) if !official => Some("medium"),
        Some(ReasoningLevel::High) => Some("high"),
        Some(ReasoningLevel::XHigh) if !official => Some("xhigh"),
        Some(ReasoningLevel::Max) => Some("max"),
        _ => {
            return Err(HarnessError::Protocol(if official {
                "Official DeepSeek models support minimal (off), low, high, and max reasoning"
                    .into()
            } else {
                "DeepSeek gateway routes support minimal, low, medium, high, xhigh, and max reasoning".into()
            }));
        }
    };
    let options = options::effective(request)?;
    let cwd = std::path::absolute(&request.cwd)?;
    let mut config = json!({
        "type": "start", "sessionId": session, "resume": request.resume.is_some(),
        "dshHome": home, "cwd": cwd, "model": model, "provider": provider,
        "sharedHome": shared_home, "access": request.access, "plan": request.plan,
        "sandbox": request.sandbox, "slashSource": slash::source(), "policySource": POLICY, "controlSource": CONTROL, "childControlSource": CHILD_CONTROL, "environmentSource": ENVIRONMENT,
        "mcp": request.mcp.iter().chain(request.extra_mcp.iter()).collect::<Vec<_>>()
    });
    if request.env.contains_key("ZERON_DEEPSEEK_LOCAL_PROFILE") {
        config["localProfile"] = true.into();
        config["carrierSource"] = CARRIER.into();
    }
    if let Some(effort) = effort {
        config["reasoningEffort"] = effort.into();
    }
    if let Some(max_tokens) = options.max_tokens {
        config["maxTokens"] = max_tokens.into();
    }
    config["webSearch"] = options.web_search.into();
    if !request.disable_native_subagents {
        config["teamControlSource"] = TEAM_CONTROL.into();
        if let Some(enabled) = options.agent_teams {
            config["agentTeams"] = enabled.into();
        }
    }
    if let Some(instructions) = options.system_prompt {
        config["systemPrompt"] = instructions.into();
    }
    Ok(config)
}

/// A title run's start config: the ordinary run's shape re-pointed at the
/// tool-less `sdk-minimal` profile (`title` is the shim's switch), with the
/// shared title instructions as its system prompt and a hard output cap.
/// A title always opens a fresh session and takes no MCP servers, reasoning
/// effort, or plan flag: the `sdk-minimal` profile it runs carries no commands
/// service, so a title run has nothing that could act on a plan command.
fn title_configuration(
    request: &RunRequest,
    home: &Path,
    session: &str,
) -> Result<Value, HarnessError> {
    let mut config = configuration(request, home, session)?;
    config["title"] = true.into();
    config["systemPrompt"] = crate::TITLE_INSTRUCTIONS.into();
    config["maxTokens"] = 32.into();
    config["mcp"] = json!([]);
    config["resume"] = false.into();
    config.as_object_mut().unwrap().remove("reasoningEffort");
    config.as_object_mut().unwrap().remove("plan");
    Ok(config)
}

#[async_trait]
impl Harness for DeepSeekHarness {
    fn id(&self) -> HarnessId {
        HarnessId::DeepSeek
    }
    fn display_name(&self) -> &str {
        "DeepSeek Harness"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    /// The shim enters the runtime's plan mode with `/plan` before the first
    /// prompt, so the toggle this advertises does something (SUR-53).
    fn supports_plan(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        EFFORTS
    }
    fn access_modes(&self) -> &[AccessMode] {
        &[
            AccessMode::Supervised,
            AccessMode::AutoAcceptEdits,
            AccessMode::FullAccess,
        ]
    }
    fn installed(&self) -> bool {
        node().is_some() && sdk_installed(&self.sdk_root)
    }
    fn executable_path(&self) -> Option<PathBuf> {
        sdk_installed(&self.sdk_root).then(|| {
            self.sdk_root
                .join("node_modules/@deepseek-ai/dsh/lib/bin.js")
        })
    }
    fn authoritative_prompt_end(&self) -> bool {
        true
    }
    fn same_runtime(&self, live: &RunRequest, next: &RunRequest) -> bool {
        live.model == next.model
            && live.reasoning == next.reasoning
            && options::same(live, next)
            && live.cwd == next.cwd
            && live.access == next.access
            && live.plan == next.plan
            && live.sandbox == next.sandbox
            && live.mcp == next.mcp
            && live.extra_mcp == next.extra_mcp
            && live.env == next.env
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        let mut models = static_models();
        if let Some(local) = shared::discover(&self.sdk_root).await {
            models.extend(local);
        }
        Ok(models)
    }
    fn fallback_models(&self) -> Vec<Model> {
        static_models()
    }
    async fn model_catalog(&self, _force: bool) -> Result<ModelCatalog, HarnessError> {
        Ok(ModelCatalog {
            models: self.models().await?,
            source: if shared_enabled() {
                "sdk-local"
            } else {
                "sdk-bundled"
            },
        })
    }
    async fn commands_for(&self, cwd: &Path) -> Result<Vec<SlashCommand>, HarnessError> {
        Ok(slash::discover(&self.sdk_root, cwd).await.unwrap_or_default())
    }
    fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
        let Some(node) = node() else { return Ok(None) };
        let mut hash = Sha256::new();
        for path in [&node, &self.sdk_root] {
            hash.update(path.as_os_str().as_encoded_bytes());
            if let Ok(meta) = path.metadata() {
                hash.update(format!("{:?}:{}", meta.modified().ok(), meta.len()));
            }
        }
        hash.update(SDK_VERSION);
        // The cache is also stale when this host changes the available controls.
        hash.update(serde_json::to_vec(&options::catalog()).expect("serializable model options"));
        shared::fingerprint(&mut hash);
        Ok(Some(ModelContext {
            hash: format!("{:x}", hash.finalize()),
            binary_path: node,
            binary_version: Some(SDK_VERSION.into()),
            sample_fingerprint: None,
            cacheable: true,
        }))
    }
    /// An isolated title run: the ordinary sidecar, on the `sdk-minimal`
    /// profile with no agent tools and a 32-token cap.
    async fn run_title(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let session = uuid::Uuid::new_v4().to_string();
        let config = title_configuration(&request, &self.home, &session)?;
        self.sidecar(request, config, session, controls)
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let mut request = request;
        shared::stamp(&mut request)?;
        let session = request
            .resume
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let config = configuration(&request, &self.home, &session)?;
        self.sidecar(request, config, session, controls)
    }
}

impl DeepSeekHarness {
    /// Spawn the sidecar for a prepared start config and stream its events.
    fn sidecar(
        &self,
        request: RunRequest,
        config: Value,
        session: String,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let node = node().ok_or_else(|| {
            HarnessError::NotInstalled("Node >=24.9 is required for the DeepSeek SDK".into())
        })?;
        if !sdk_installed(&self.sdk_root) {
            crate::install::auto_install_deepseek();
            return Err(HarnessError::NotInstalled(format!(
                "Install @deepseek-ai/dsh-sdk-client@{SDK_VERSION} and @deepseek-ai/dsh@{SDK_VERSION} into {} (ZERON_DEEPSEEK_SDK_DIR)",
                self.sdk_root.display()
            )));
        }
        let environment = launch_environment(&request)?;
        // The official route's credential, and only its: any other route
        // resolves its own through DSH (a stored `apiKeyEnv` or an account
        // grant), so requiring this key would refuse every gateway model.
        let provider = request
            .env
            .get("ZERON_DEEPSEEK_PROVIDER")
            .map(String::as_str)
            .unwrap_or(DEFAULT_PROVIDER);
        if provider == DEFAULT_PROVIDER
            && !environment
                .get(std::ffi::OsStr::new("DEEPSEEK_API_KEY"))
                .is_some_and(|v| !v.to_string_lossy().trim().is_empty())
        {
            return Err(HarnessError::NotSignedIn(
                "Set DEEPSEEK_API_KEY in DeepSeek provider settings or the launching environment"
                    .into(),
            ));
        }
        let mut command = Command::new(&node);
        command
            .arg("--input-type=module")
            .arg("-e")
            .arg(SHIM)
            .arg(&self.sdk_root)
            .current_dir(&request.cwd)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(test)]
        if let Some(runtime) = &self.test_runtime {
            command.arg(runtime);
        }
        for (key, value) in environment {
            command.env(key, value);
        }
        crate::compose_child_path(&mut command, &node);
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn().map_err(|e| {
            crate::executable::spawn_error(e, Some(Path::new(&request.cwd)), || {
                node.display().to_string()
            })
        })?;
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            let _lease = controls.execution_lease.clone();
            if let Err(error) = run_child(child, &request, config, &session, controls, &tx).await {
                let error = crate::redact_secrets(&error.to_string());
                let _ = tx
                    .send(Ok(AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: Some(error),
                        session_id: Some(session),
                    }))
                    .await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

async fn write(stdin: &mut crate::process::ChildStdin, value: Value) -> Result<(), HarnessError> {
    let mut bytes =
        serde_json::to_vec(&value).map_err(|e| HarnessError::Protocol(e.to_string()))?;
    bytes.push(b'\n');
    stdin.write_all(&bytes).await?;
    stdin.flush().await?;
    Ok(())
}

async fn run_child(
    child: crate::process::Child,
    request: &RunRequest,
    config: Value,
    session: &str,
    mut controls: RunControls,
    tx: &mpsc::Sender<Result<AgentEvent, HarnessError>>,
) -> Result<(), HarnessError> {
    let mut child = crate::process::owned::Child::new(child);
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| HarnessError::Protocol("DeepSeek stdin is missing".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| HarnessError::Protocol("DeepSeek stdout is missing".into()))?;
    let stderr = child.stderr.take();
    let tail = crate::StderrTail::default();
    let tail_writer = tail.clone();
    let stderr_task = tokio::spawn(async move {
        if let Some(stderr) = stderr {
            let mut lines = crate::lossy_lines::lossy_lines(stderr);
            while let Ok(Some(line)) = lines.next_line().await {
                tail_writer.push(&crate::redact_secrets(&line));
            }
        }
    });
    let mut lines = crate::lossy_lines::lossy_lines(stdout);
    let mut answers = questions::Pending::default();
    let mut normalizer = normalize::Normalizer::new(session.to_owned());
    let (child_tx, mut child_rx) = mpsc::channel::<NativeChildRequest>(8);
    let mut child_pending: BTreeMap<String, tokio::sync::oneshot::Sender<Result<(), String>>> =
        BTreeMap::new();
    let mut active = true;
    let mut pending = std::collections::VecDeque::new();
    let result = async {
        write(&mut stdin, config).await?;
        write(&mut stdin, json!({ "type": "prompt", "prompt": request.prompt, "attachments": request.attachments })).await?;
        loop {
            tokio::select! {
                _ = controls.interrupt.cancelled() => {
                    answers.clear();
                    let _ = write(&mut stdin, json!({"type":"stop","pauseGoal":active})).await;
                    let _ = tokio::time::timeout(Duration::from_secs(16), child.wait()).await;
                    if active { let _ = tx.send(Ok(AgentEvent::Done { status: DoneStatus::Interrupted, result: None, error: None, session_id: Some(session.into()) })).await; }
                    break;
                }
                _ = tx.closed() => {
                    answers.clear();
                    let _ = write(&mut stdin, json!({"type":"stop"})).await;
                    let _ = tokio::time::timeout(Duration::from_secs(16), child.wait()).await;
                    break;
                }
                (id, result) = answers.next() => {
                    write(&mut stdin, json!({"type":"answer", "id":id, "result":result})).await?;
                }
                Some(control) = child_rx.recv() => {
                    if child_pending.len() >= 8 {
                        let _ = control.response.send(Err("Too many pending DeepSeek child requests".into()));
                        continue;
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    let (action, text) = match control.operation {
                        NativeChildOperation::Steer(text) => ("steer", Some(text)),
                        NativeChildOperation::Interrupt => ("interrupt", None),
                    };
                    write(&mut stdin, json!({ "type": "childControl", "id": id, "childSessionId": control.child, "action": action, "text": text })).await?;
                    child_pending.insert(id, control.response);
                }
                Some(steer) = controls.steering.recv() => {
                    if steer.config.as_ref().is_some_and(|next| next.model != request.model || next.access != request.access || next.reasoning != request.reasoning || next.cwd != request.cwd || !options::same(request, next) || next.sandbox != request.sandbox) {
                        return Err(HarnessError::Protocol("DeepSeek runtime configuration changes require a restart".into()));
                    }
                    pending.push_back(steer);
                }
                line = lines.next_line() => {
                    let Some(line) = line? else {
                        return Err(HarnessError::Protocol(crate::crash_message("DeepSeek SDK", child.try_wait().ok().flatten(), &tail)));
                    };
                    let frame: Value = serde_json::from_str(&line).map_err(|_| HarnessError::Protocol("Malformed DeepSeek sidecar frame".into()))?;
                    match frame["type"].as_str() {
                        Some("ready") => {
                            if frame["childControl"] == true {
                                controls.turn.enable_native_children(child_tx.clone());
                            }
                            tx.send(Ok(AgentEvent::SessionStarted {
                                harness: HarnessId::DeepSeek, model: request.model.clone().unwrap_or_else(|| DEFAULT_MODEL.into()), tools: vec![],
                                cwd: request.cwd.clone(), session_id: session.into(), assistant_message_id: uuid::Uuid::new_v4().to_string(),
                            })).await.map_err(|_| HarnessError::Protocol("DeepSeek event receiver closed".into()))?;
                        }
                        Some("notification") => {
                            for event in normalizer.notification(&frame)? {
                                match &event {
                                    AgentEvent::ToolCall { id, call } if call.is_subagent_spawn() => controls.turn.set_native_child_running(id, true),
                                    AgentEvent::Subagent { parent_tool_use_id, event } => match event.as_ref() {
                                        AgentEvent::Done { .. } => controls.turn.set_native_child_running(parent_tool_use_id, false),
                                        AgentEvent::UserMessage { .. } => controls.turn.set_native_child_running(parent_tool_use_id, true),
                                        _ => {}
                                    },
                                    _ => {}
                                }
                                let _ = tx.send(Ok(event)).await;
                            }
                        }
                        Some("teamBoard") => {
                            // Volatile local view: never add task data to transcript/sync logs.
                            if let Ok(board) = serde_json::from_value::<crate::NativeTeamBoard>(frame["board"].clone())
                                && board.session_id == session
                            {
                                controls.turn.publish_team_board(board);
                            }
                        }
                        Some("childControlResult") => {
                            if let Some(response) = frame["id"].as_str().and_then(|id| child_pending.remove(id)) {
                                let result = if let Some(error) = frame["error"].as_str() {
                                    Err(crate::redact_secrets(error))
                                } else if frame["result"]["accepted"] == true || frame["result"]["messageId"].as_str().is_some_and(|id| !id.is_empty()) {
                                    Ok(())
                                } else {
                                    Err("DeepSeek child operation was not acknowledged".into())
                                };
                                let _ = response.send(result);
                            }
                        }
                        Some("request") => {
                            let id = answers.new_id(&frame)?;
                            let params = &frame["params"];
                            let method = frame["method"].as_str().unwrap_or("");
                            if method == "approval/request" {
                                let tool = params["toolName"].as_str().unwrap_or("unknown tool");
                                if request.sandbox == SandboxLevel::ReadOnly {
                                    write(&mut stdin, json!({"type":"answer","id":id,"result":{"outcome":"rejected"}})).await?;
                                } else if request.access == AccessMode::FullAccess {
                                    write(&mut stdin, json!({"type":"answer","id":id,"result":{"outcome":"allowed-once"}})).await?;
                                } else {
                                    let question = crate::approval::tool("DeepSeek Harness", tool, params["reason"].as_str());
                                    let response = (controls.request_input)(vec![question.clone()]);
                                    answers.push(id, async move {
                                        questions::approval_result(&question.id, response.await.unwrap_or_default())
                                    });
                                }
                            } else if method == "user-question/ask" {
                                let batch = questions::Batch::parse(params)?;
                                let response = (controls.request_input)(batch.questions.clone());
                                answers.push(id, async move {
                                    batch.result(response.await.unwrap_or_default())
                                });
                            } else {
                                write(&mut stdin, json!({"type":"answer","id":id,"result":{"cancelled":true}})).await?;
                            }
                        }
                        Some("requestCancelled") => answers.cancel(&frame)?,
                        // A native command's direct output (`/goal`, `/compact`)
                        // never enters model history, so the sidecar forwards it
                        // as a notice: show it as the turn's text. Commands that
                        // started model activity send none (the reply is already
                        // in the assistant stream).
                        Some("notice") => {
                            let text = frame["text"].as_str().unwrap_or_default();
                            if !text.is_empty() {
                                let _ = tx.send(Ok(AgentEvent::TextDelta { text: text.into() })).await;
                            }
                        }
                        Some("done") => {
                            let reason = frame["finishReason"].as_str().unwrap_or("error");
                            let status = done_status(reason);
                            let error = (status == DoneStatus::Errored).then(|| normalizer.error.clone().unwrap_or_else(|| format!("DeepSeek activity ended: {reason}")));
                            let _ = tx.send(Ok(AgentEvent::Done { status, result: frame["finalResponse"].as_str().map(str::to_owned), error, session_id: Some(session.into()) })).await;
                            active = false;
                        }
                        Some("error") => return Err(HarnessError::Protocol(frame["message"].as_str().unwrap_or("DeepSeek SDK failed").into())),
                        Some("stopped") => break,
                        _ => return Err(HarnessError::Protocol("Unknown DeepSeek sidecar frame".into())),
                    }
                }
            }
            if !active && let Some(steer) = pending.pop_front() {
                let _ = tx.send(Ok(AgentEvent::Steered { assistant_message_id: steer.message_id, next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()) })).await;
                write(&mut stdin, json!({"type":"prompt","prompt":steer.prompt,"attachments":steer.attachments})).await?;
                active = true;
                normalizer.error = None;
            }
        }
        Ok(())
    }.await;
    drop(stdin);
    child.shutdown(Duration::from_secs(2)).await;
    stderr_task.abort();
    let _ = stderr_task.await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(cwd: &Path) -> RunRequest {
        serde_json::from_value(json!({
            "prompt": "first",
            "model": null,
            "reasoning": null,
            "cwd": cwd,
            "sandbox": "workspace-write",
            "resume": null,
            "access": "supervised"
        }))
        .unwrap()
    }

    #[test]
    fn official_models_reasoning_and_system_instructions_are_validated() {
        let dir = tempfile::tempdir().unwrap();
        let mut request = request(dir.path());
        assert_eq!(
            configuration(&request, dir.path(), "session").unwrap()["model"],
            DEFAULT_MODEL
        );
        request.model = Some("deepseek-chat".into());
        assert!(configuration(&request, dir.path(), "session").is_err());
        request.model = None;
        for (level, wire) in [
            (ReasoningLevel::Minimal, "off"),
            (ReasoningLevel::Low, "low"),
            (ReasoningLevel::High, "high"),
            (ReasoningLevel::Max, "max"),
        ] {
            request.reasoning = Some(level);
            assert_eq!(
                configuration(&request, dir.path(), "session").unwrap()["reasoningEffort"],
                wire
            );
        }
        for level in [
            ReasoningLevel::Medium,
            ReasoningLevel::XHigh,
            ReasoningLevel::Ultra,
            ReasoningLevel::Persistent,
            ReasoningLevel::Ultracode,
            ReasoningLevel::Ultrathink,
        ] {
            request.reasoning = Some(level);
            assert!(configuration(&request, dir.path(), "session").is_err());
        }
        request.reasoning = None;
        request.system_instructions = Some("  compact host instructions  ".into());
        assert_eq!(
            configuration(&request, dir.path(), "session").unwrap()["systemPrompt"],
            "compact host instructions"
        );
    }

    #[test]
    fn output_picker_presets_reach_the_sdk_as_numbers_and_default_is_omitted() {
        let dir = tempfile::tempdir().unwrap();
        let mut req = request(dir.path());
        for model in static_models() {
            req.model = Some(model.id);
            let option = model.options.iter().find(|o| o.id == "maxTokens").unwrap();
            assert_eq!(option.default_choice, "default");
            assert!(model.options.iter().any(|o| o.id == "webSearch"));
            assert_eq!(option.choices.len(), 6);
            for choice in &option.choices {
                req.model_options
                    .insert("maxTokens".into(), json!(choice.id));
                let cfg = configuration(&req, dir.path(), "chat").unwrap();
                if choice.id == option.default_choice {
                    assert!(cfg.get("maxTokens").is_none());
                } else {
                    assert_eq!(cfg["maxTokens"], choice.id.parse::<u64>().unwrap());
                }
            }
        }
    }

    #[test]
    fn output_limits_preserve_numeric_api_clients_and_reject_invalid_settings_before_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let harness = DeepSeekHarness::new();
        let mut live = request(dir.path());
        live.model_options.insert("maxTokens".into(), json!(1234));
        let cfg = configuration(&live, dir.path(), "chat").unwrap();
        assert_eq!(cfg["maxTokens"], 1234);
        for invalid in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!(9_007_199_254_740_992u64),
            json!(""),
            json!(" 4096"),
            json!("+4096"),
            json!("1234"),
            json!("65536"),
            json!("4e3"),
            json!(null),
            json!(true),
            json!({}),
        ] {
            let mut next = live.clone();
            next.model_options
                .insert("maxTokens".into(), invalid.clone());
            assert!(
                configuration(&next, dir.path(), "chat").is_err(),
                "{invalid}"
            );
            assert!(!harness.same_runtime(&live, &next), "{invalid}");
        }
    }

    #[test]
    fn reuse_requires_the_same_effective_chat_options_and_system_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let harness = DeepSeekHarness::new();
        let live = request(dir.path());
        assert!(
            configuration(&live, dir.path(), "chat")
                .unwrap()
                .get("maxTokens")
                .is_none()
        );
        let mut next = live.clone();
        next.model_options
            .insert("maxTokens".into(), json!("default"));
        next.model_options.insert("webSearch".into(), json!("on"));
        next.system_instructions = Some("  ".into());
        assert!(harness.same_runtime(&live, &next));
        next.model_options.insert("maxTokens".into(), json!("4096"));
        assert!(!harness.same_runtime(&live, &next));
        let mut live = next.clone();
        live.model_options.insert("maxTokens".into(), json!(4096));
        assert!(harness.same_runtime(&live, &next));
        next.system_instructions = Some("A".into());
        assert!(!harness.same_runtime(&live, &next));
        live.system_instructions = Some(" A ".into());
        assert!(harness.same_runtime(&live, &next));
        next.model_options.insert("webSearch".into(), json!("off"));
        assert!(!harness.same_runtime(&live, &next));
    }

    #[test]
    fn provider_routes_and_title_runs_keep_their_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let mut request = request(dir.path());
        request
            .env
            .insert("ZERON_DEEPSEEK_PROVIDER".into(), "opencode-go".into());
        request.model = Some("deepseek-v4.1-flash".into());
        let config = configuration(&request, dir.path(), "session").unwrap();
        assert_eq!(config["provider"], "opencode-go");
        assert_eq!(config["model"], "deepseek-v4.1-flash");
        for (level, wire) in [
            (ReasoningLevel::Minimal, "minimal"),
            (ReasoningLevel::Medium, "medium"),
            (ReasoningLevel::XHigh, "xhigh"),
        ] {
            request.reasoning = Some(level);
            assert_eq!(
                configuration(&request, dir.path(), "session").unwrap()["reasoningEffort"],
                wire
            );
        }
        for bad in ["", "OpenCode Go", "../escape", "-leading", "a/b"] {
            request
                .env
                .insert("ZERON_DEEPSEEK_PROVIDER".into(), bad.into());
            assert!(configuration(&request, dir.path(), "session").is_err());
        }

        request
            .env
            .insert("ZERON_DEEPSEEK_PROVIDER".into(), DEFAULT_PROVIDER.into());
        request.model = None;
        request.plan = true;
        request.reasoning = Some(ReasoningLevel::High);
        request.system_instructions = Some("host instructions".into());
        request
            .model_options
            .insert("maxTokens".into(), json!("32768"));
        let title = title_configuration(&request, dir.path(), "title-session").unwrap();
        assert_eq!(title["title"], true);
        assert_eq!(title["systemPrompt"], crate::TITLE_INSTRUCTIONS);
        assert_eq!(title["maxTokens"], 32);
        assert!(title.get("plan").is_none());
        assert!(title.get("reasoningEffort").is_none());
    }

    #[test]
    fn host_tool_credentials_reach_the_isolated_environment() {
        let dir = tempfile::tempdir().unwrap();
        let mut request = request(dir.path());
        request
            .env
            .insert("ZERON_RUN_FILE".into(), "C:/run/state.json".into());
        request
            .env
            .insert("ZERON_ORIGIN".into(), "chat:test".into());
        request
            .env
            .insert("ZERON_UNRELATED".into(), "blocked".into());
        let env = launch_environment(&request).unwrap();
        assert_eq!(
            env.get(&OsString::from("ZERON_RUN_FILE")).unwrap(),
            "C:/run/state.json"
        );
        assert_eq!(
            env.get(&OsString::from("ZERON_ORIGIN")).unwrap(),
            "chat:test"
        );
        assert!(!env.contains_key(&OsString::from("ZERON_UNRELATED")));
    }
}
