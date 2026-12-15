# Pi native RPC

Zeron launches `pi --mode rpc` directly. Pi 0.85.1 or newer is required; 0.85.1
is covered by a real-process test with a local mock provider. Protocol details
and the acceptance barrier are in [PROTOCOL.md](../crates/harness/src/pi/PROTOCOL.md).

Install and authenticate Pi through its CLI. `PI_EXECUTABLE` selects an explicit
Pi executable; otherwise Zeron uses its usual PATH, login-shell and install-dir
discovery. `PI_CODING_AGENT_DIR` continues to control Pi settings and credentials.
`PI_ACP_EXECUTABLE` and `PI_ACP_PI_COMMAND` are no longer used. Zeron neither
installs nor launches `pi-acp`, and existing adapter files need not be deleted.

Sessions retain their native UUID and JSONL history. Zeron records the UUID to
absolute file mapping in `PI_CODING_AGENT_DIR/zeron-sessions` (normally
`~/.pi/agent/zeron-sessions`). For older chats it also reads
`~/.pi/pi-acp/session-map.json`, then searches native session directories,
including configured `sessionDir` locations. It validates the session header
before reopening the exact file. A session that cannot be found starts a new
conversation with a visible notice, as other harnesses do. A session that Pi has not yet
written can retain its UUID through `--session-id` only after ordered native
queries prove it has no conversation or extension entries. The proof is revoked
before another input is sent. Unsaved custom extension state cannot be recreated:
Pi only materializes it after its first assistant response, so if that file
never existed the chat continues in a new session with the same notice. Session changes made by extensions
refresh the UUID and file mapping before turn completion.

Models and supported thinking levels come from native RPC discovery. The
Thinking option can disable reasoning. Unsupported saved effort levels are
clamped to a supported lower level. Discovery uses a temporary no-session
process; model switches do not persist global defaults. Commands and skills
are discovered in the workspace. Pi controls project-extension trust.

Steering queues at a model step boundary and starts immediately when idle.
When no steering mode is configured, Zeron selects Pi's `all` mode, so messages
queued before the next model call enter that call together. Pi persists this
mode in its global settings. A mode already set in Pi's global or project
settings (including one chosen with `/steering`) is never overwritten.
Each input is sent as soon as the preceding preflight and ordered state query
finish, without waiting for earlier queued inputs to be consumed or adding a
batching delay. Inputs arriving after a model call starts belong to a later step.
Zeron confirms each original message only when Pi consumes it. Extension commands
and inputs handled without a model run retain serialized delivery.
Interrupt clears queues, aborts
the run and terminates the owned process tree after a grace period. A completed
model iteration (`agent_end`) alone does not close the turn: retries,
compaction and handled extension commands follow the native lifecycle.

Extension `select`, `confirm`, `input` and `editor` dialogs use Zeron questions.
Editor content preserves whitespace and prefill; desktop supports Shift+Enter
and iOS uses a multiline editor. Timeouts and interruption remove pending
questions. Notifications appear in the transcript. Terminal-only extension UI
such as widgets and custom TUI components is not rendered.

Image attachments are sent as native image blocks; image-only tool results
do not yet render inline in Zeron.

## Native workers

[Zeron Pi Workers](../crates/harness/src/pi/zeron-pi-workers/README.md) is a
Pi package bundled with the harness, separate from the temporary MCP bridge
used for side chats. No global installation is made. Enable **Native
subagents** for Pi under Settings → Providers. Choose **Delegation → Manual**
(confirm launches, the default) or opt into **Auto** for independent work in
that chat. Disabling the provider switch overrides the catalog choice on
subsequent launches. Existing side-chat delegation remains separate.

For example: “Use an Explorer to trace this flow and a Reviewer to identify
missing tests, then reconcile their findings.” Explorer, Reviewer and Planner
use the parent model in separate read-only Pi processes with bounded work,
not separate OS sandboxes. The package README covers limitations, testing in
standalone Pi, and continuation via the parent's `pi_send_input` tool.

The host grants the bundled extension only to eligible root chats. Each
launch receives private temporary configuration. Child messages and tool
events are tagged with the original worker ID and folded into Zeron's existing
Subagents documents. The parent gets a short result; a child completes only
on its own terminal event. Live per-child controls use a separate authenticated
loopback stream, not slash commands in the conversation. The resumed worker
keeps its original ID; a missing session fails rather than silently starting
over. Restarting the app does not restart abandoned work.

Validation:

```sh
cargo test -p zeron-harness --features native-fixture
cargo test -p zeron-engine --lib --test misc --test acp_lifecycle --test message_queue --test e2e
cargo test -p zeron-harness --test pi_live -- --ignored --nocapture
cargo check -p zeron-ui --tests
cargo build -p zeron-mobile --features bindgen
```

The ignored Pi test requires an installed CLI and uses isolated settings and a
local provider; it makes no model API requests. Native iOS UI compilation still
requires Xcode on macOS.
