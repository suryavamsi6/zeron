# Oh My Pi native RPC

Zeron launches `omp --mode rpc-ui --allow-home` directly. Oh My Pi 18.11.0 or
newer is required; 18.11.1 is covered by a real-process test with a local mock
provider. OMP's RPC is a superset of Pi's, so Zeron reuses the Pi transport,
event normalizer, dialogs and MCP bridge, and drives OMP's own turn lifecycle.
Protocol details are in [PROTOCOL.md](../crates/harness/src/omp/PROTOCOL.md);
see [Pi native RPC](pi.md) for the shared behavior.

Install with `curl -fsSL https://omp.sh/install | sh` (Windows:
`irm https://omp.sh/install.ps1 | iex`) and sign in with `omp login`. Zeron
does not manage OMP credentials. **Settings → Providers → Oh My Pi** points
you to the terminal instead of offering an account action Zeron cannot complete.
Use the same OMP installation and profile used by the desktop. `OMP_EXECUTABLE`
selects an explicit executable; otherwise Zeron uses its usual PATH, login-shell
and install-dir discovery (`~/.local/bin`, `~/.bun/bin`, and
`%LOCALAPPDATA%\omp` on Windows). The agent directory follows OMP: a named
profile (`OMP_PROFILE`, or `PI_PROFILE`), then `PI_CODING_AGENT_DIR`, then
`~/.omp/agent`.

Sessions retain their native id and JSONL history. Zeron records the id to
absolute file mapping in `<agent>/zeron-sessions` and reopens the exact file
with `--resume` after validating its header. OMP writes the file only at the
first turn, so a chat that never ran a turn starts fresh without a notice. A
session file that cannot be found starts a new conversation with a visible
notice. Slash commands that switch sessions (`/new`, extension commands)
refresh the id and file mapping before the turn completes.

Models and thinking levels come from `omp models --json`, which needs no model
requests. The Thinking option can disable reasoning; unsupported saved effort
levels are clamped to a supported lower level, or to the lowest supported
level when none is lower. Model switches do not persist
global defaults. Commands come from `get_available_commands` and
`available_commands_update`, including extension commands and `skill:*`
entries; OMP builtins such as `/compact` run natively and their output appears
in the transcript.

In the desktop Oh My Pi model tab, type `provider/` to narrow the existing
catalog to providers by ID prefix, or `provider/model` to find an ID or label
within those providers. This keeps the catalog's labels and order. It is not
a live model list. In a local, idle and connected Oh My Pi 19.8.3+ chat,
select **Browse live models** from the Oh My Pi model picker to inspect
Recent and Quick roles in OMP order. That browser is read-only: use the normal
picker for model changes or the Oh My Pi terminal for role-aware switching.
The live list does not identify the active role or manage its assignments.

Steering queues at a model step boundary and starts immediately when idle.
Zeron always selects OMP's `all` steering mode, which OMP keeps per session, so
messages queued before the next model call enter that call together. Each input
completes once, with its `prompt_result` or a local completion; the turn ends
when every input has completed and background work has settled
(`session_settled`). Work that a background job starts after the turn ends
appears as a new turn. Interrupt sends `abort_and_restore_queue`, discards the
withdrawn queue, and terminates the owned process tree after a grace period.

Extension and `ask` dialogs (`select`, `confirm`, `input`, `editor`) use Zeron
questions; timeouts, OMP cancellations and interruption remove pending
questions. For the OMP 19.8.3 `form` protocol, Zeron projects a narrow untimed
subset into native choices: labelled radio and checkbox groups or select lists,
inside fieldsets with plain-text legends. Each field needs an explicit choice;
the composer cannot send free text as an answer. Pre-checked options
and other defaults do not become choices on the user's behalf. Zeron does not
render the HTML or open references. Timed forms, free-text or credential fields,
and unsupported shapes are cancelled without answers; use the Oh My Pi terminal
for those. If the host or transport stalls, Oh My Pi still owns its own timer and
can apply its defaults independently; Zeron does not send `timedOut` for forms.
Notifications and OMP error notices appear in the transcript.
Terminal-only extension UI is not rendered.

Zeron's tools follow the run's mode (`docs/mcp.md`). CLI-first runs get the
`zeron` CLI and its instructions through `--append-system-prompt`, which
replaces the user's `APPEND_SYSTEM.md` for that run. MCP runs use the Pi MCP
bridge loaded with `--extension`; its tools are registered as essential,
because OMP hides discoverable extension tools from the model until searched.

### Subagents

When OMP supports its worker-event subscription, an OMP task that actually
spawns workers creates a separate entry for each one in **Subagents**. Select
a row to read that worker's transcript. Workers sharing a task or role keep
separate conversations. The row uses OMP's reported agent/role name and
description; configured roles that have not run are not workers.

Zeron records live worker messages and tools in its own session documents.
At attachment it also requests prior messages for workers OMP still lists as
active. Finished transcripts that Zeron recorded can be reopened without
OMP running; it cannot reconstruct workers that finished before it connected.
If a prior transcript is unavailable or too large, the row explains the gap
and live updates can still arrive. Selecting a row opens the transcript.
With OMP 19.8.3 or later, the existing Zeron subagent controls can steer or
stop a worker that is still live in the same parent RPC session. A control is
reported as accepted only after OMP acknowledges it; the actual transcript
and completion state still come from OMP. Older OMP versions without worker
controls can still run normal chats and see the events their version exposes.

Validation:

```sh
cargo test -p zeron-harness --features native-fixture --test omp_rpc
cargo test -p zeron-engine --test misc omp_
cargo test -p zeron-harness --test omp_live -- --ignored --nocapture
```

The ignored OMP tests require an installed CLI. They use an isolated home and
agent directory with a local provider, and make no model API requests.

### Dedicated OMP edition

The optional **Zeron OMP** build only registers and runs the Oh My Pi harness.
Use OMP's own provider and model configuration (including `omp login`); do not
copy API keys or OAuth files into Zeron. The legacy harness identifiers are
kept for reading synced transcripts, but an old conversation cannot submit a
turn through this edition. Open a new OMP chat to continue with that harness.

The desktop and its bundled engine must both be compiled with `omp-only`.
The edition uses an isolated app ID and engine endpoint (27974). On Windows
its default engine data is `%LOCALAPPDATA%\Zeron OMP`; on Linux/macOS it is
`~/.zeron-omp`. Advanced overrides are `ZERON_OMP_DATA_DIR` and
`ZERON_OMP_IPC_PORT`. The Windows setup uses a separate path, Add/Remove
Programs entry and Start menu shortcut. It does not register the stable Zeron
URL handler or follow stable app updates. It shares OMP's CLI/profile by
design. Existing Zeron installations and their settings are not migrated.

OMP's model backends, reasoning, sessions, slash commands, skills, tool
calls, native worker transcripts and supported structured questions still
work through the OMP adapter. Provider sign-in and sign-out belong to OMP; Zeron does not display linked
accounts, provider usage or quota. Arbitrary extension UI, unsupported forms,
and TUI-only management commands still belong in the Oh My Pi terminal. Zeron
does not launch the terminal workflow or start a sign-in on your behalf. The
edition does not bypass approvals or present file rewrites as session history
operations. This preview runs OMP on this computer only;
synced remote transcripts remain readable. It does not start Cloud agents or
inherit the execution host of an older remote parent chat.

### Conversation history preview

With a local idle OMP 19.8.3+ runtime, open **Browse Oh My Pi conversation
history** in the chat command palette. The read-only preview marks the current
branch and can hide alternatives. It requests the flat OMP entry index to
avoid deeply nested trees, and exposes only up to 200 recent user and assistant
text excerpts. Tool results, internal reasoning and session paths are omitted.

This preview does not rewind or restore workspace files. It also does not move
the provider leaf or create a provider fork. Zeron's existing side-chat fork is
a different feature; it is not a fork of a selected OMP journal entry. Closing
the runtime disables this preview until a local OMP session is running again.
