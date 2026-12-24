//! Where the Rust tests find a Luau fixture: ui/'s own (`ui/<name>`), or a
//! built-in plugin's (`plugins-builtin/<id>/tests/<name>`), mounted in a
//! copy of ui/ made for that plugin the way scripts/ci/test-zgx.sh stages
//! its Luau tests (`plugin_tests`): ui/ without its own tests, the plugin's
//! fixtures and worlds beside app.luau. Orchestrators uses static app modules
//! gated by the same account-switch state as production. A test names the fixture
//! alone, so it finds it on either side of a move into a plugin.
//!
//! A plugin's copy is made once a test process, in the target folder
//! (`plugin-stages/<id>-<pid>`), its files hard links where they can be;
//! ones a day old are cleared as a new one is made.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use zgx::reactive::Runtime;
use zgx_script::ScriptHost;

fn app() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The host of fixture `name`, wherever it is (see the module's comment).
pub(crate) fn host(runtime: &Runtime, name: &str) -> ScriptHost {
    let path = path(name);
    configured(ScriptHost::new(runtime, &path), &path)
}

/// `host`, of the fixture at `path`, given what its folder's zgx.json says
/// (a plugin's stage has one; ui/ none), as `zgx test` and `zgx run` do.
pub(crate) fn configured(host: ScriptHost, path: &Path) -> ScriptHost {
    let dir = path.parent().expect("a fixture's folder");
    let config = zgx_script::app_config::read(dir).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    config.apply(host)
}

/// Fixture `name`'s path: ui/'s, or in its plugin's stage.
pub(crate) fn path(name: &str) -> PathBuf {
    let ui = app().join("ui").join(name);
    if ui.is_file() {
        return ui;
    }
    let builtin = app().join("plugins-builtin");
    let mut owners = std::fs::read_dir(&builtin)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|plugin| plugin.join("tests").join(name).is_file());
    let plugin = owners.next().unwrap_or_else(|| panic!("no fixture {name} in ui/ nor in plugins-builtin/*/tests"));
    stage(&plugin).join(name)
}

static STAGES: Mutex<Option<HashMap<PathBuf, PathBuf>>> = Mutex::new(None);

fn stage(plugin: &Path) -> PathBuf {
    // Its real path, as the script's (zgx resolves a replacement's folder
    // through links).
    let plugin = plugin.canonicalize().expect("the plugin's folder");
    let mut stages = STAGES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let stages = stages.get_or_insert_with(HashMap::new);
    if let Some(stage) = stages.get(&plugin) {
        return stage.clone();
    }
    let id = plugin.file_name().and_then(|n| n.to_str()).expect("the plugin's id").to_string();
    let exe = std::env::current_exe().expect("the test binary");
    // target/<profile>/deps/<binary> -> target/<profile>/plugin-stages
    let root = exe.parent().and_then(Path::parent).expect("the target folder").join("plugin-stages");
    std::fs::create_dir_all(&root).expect("plugin-stages");
    clear_old(&root);
    let stage = root.join(format!("{id}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    copy_tree(&app().join("ui"), &stage, true);
    std::fs::create_dir_all(stage.join("tests")).expect("the stage's tests");
    if plugin.join("app").is_dir() {
        let luaurc = stage.join(".luaurc");
        let mut config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&luaurc).expect("ui/.luaurc")).expect("ui/.luaurc is JSON");
        config["aliases"][id.as_str()] = serde_json::Value::from(plugin.join("app").to_string_lossy().into_owned());
        // A link to ui/'s own (`copy_tree`): written through, it would be
        // ui/'s that changed. The stage's is a file of its own.
        std::fs::remove_file(&luaurc).expect("the stage's .luaurc");
        std::fs::write(&luaurc, serde_json::to_vec_pretty(&config).unwrap()).expect("the stage's .luaurc");
    }
    for entry in std::fs::read_dir(plugin.join("tests")).into_iter().flatten().flatten() {
        let file = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".luau") || name.ends_with(".test.luau") {
            continue;
        }
        let to = stage.join(&name);
        assert!(!to.exists(), "{name} is the app's too: name {id}'s fixture its own ({})", file.display());
        link_or_copy(&file, &to);
    }
    stages.insert(plugin, stage.clone());
    stage
}

/// `from` into `to`, leaving out its top-level tests/ when `top`.
fn copy_tree(from: &Path, to: &Path, top: bool) {
    std::fs::create_dir_all(to).expect("a stage folder");
    for entry in std::fs::read_dir(from).expect("ui/").flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            if top && entry.file_name() == "tests" {
                continue;
            }
            copy_tree(&path, &target, false);
        } else {
            link_or_copy(&path, &target);
        }
    }
}

fn link_or_copy(from: &Path, to: &Path) {
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).unwrap_or_else(|e| panic!("{} -> {}: {e}", from.display(), to.display()));
    }
}

/// Stages a day old, from runs that are long over.
fn clear_old(root: &Path) {
    let day = Duration::from_secs(24 * 60 * 60);
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok())
            .is_some_and(|age| age > day);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The plugin fixture exercises static app code, with the account switch off/on/off.
#[test]
fn the_orchestrators_fixture_gates_its_static_app_ui() {
    use zgx_script::testing::TestApp;
    let path = path("orchestrators_proof_fixture.luau");
    assert!(!path.starts_with(app().join("ui")));
    assert!(!path.with_file_name("zgx.json").exists(), "no app override config");
    let mut app = TestApp::new(|runtime| host(runtime, "orchestrators_proof_fixture.luau"));
    app.frames(2);
    assert_eq!(app.error(), None);
    assert!(app.find("#orch-proof").is_none());
    app.host.set_state("orch_proof_on", zgx_script::Value::Bool(true)).expect("the state");
    app.frames(2);
    assert_eq!(app.text("#orch-proof"), "Orchestrators");
    app.host.set_state("orch_proof_on", zgx_script::Value::Bool(false)).expect("the state");
    app.frames(2);
    assert!(app.find("#orch-proof").is_none());
    assert_eq!(app.error(), None);
}
