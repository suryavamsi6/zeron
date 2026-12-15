# DeepSeek Harness in Zeron

Zeron talks to the official DeepSeek Harness SDK over newline-delimited
JSON-RPC. The Rust driver starts a pinned Node sidecar; no ACP adapter or web
view is involved. This is a separate provider, not a replacement for Codex,
Claude Code, or other agents.

## Setup and data

Select **DeepSeek Harness** in the agent picker. Installation requires Node
24.9 or newer with npm; Zeron installs the lockfile-pinned SDK into its own
directory. Configure a DeepSeek API key under the provider's account settings,
or set `DEEPSEEK_API_KEY` in the host's environment. No DeepSeek web-account
login is required. `ZERON_DEEPSEEK_HOME` overrides the isolated DSH home;
`ZERON_DEEPSEEK_SDK_DIR` overrides the managed install location. Do not point
the install override at an unrelated Node project.

## Use local DeepSeek providers (optional)

On the machine running Zeron, finish signing in through DSH first. Install
the managed SDK as above, then enable **Use local DeepSeek providers** in
DeepSeek settings. Refresh models and pick a provider/model for a new chat.
Flash and V4 Pro retain their usual isolated API-key path by default.

This switch trusts installed SDK plugins and the local DSH runtime. Only
enable it for a home you control. Discovery can contact configured provider
catalogs. DSH reads its own credential store; there is no OAuth-token export
or second login in Zeron. Zeron's normal tool approvals still apply.

- Zeron looks at absolute `DSH_HOME`, otherwise `~/.dsh`. In the SDK profile
  it overlays `llm-pi-ai` provider rows from web, desktop, then SDK (later
  definitions win), plus registered `dsh-opencode-go` adapters. Use credential
  references, not inline secrets. This is not a general Desktop plugin import.
- The picker shows reasoning levels reported by the exact local adapter
  that Zeron can represent. A local model can take image attachments only if
  it declares image input. Zeron checks the selected route at launch; an
  unrelated model with the same name does not inherit Flash's image support.
- Keep the local bridge running for `dsh-model-codex`. A static model listing
  does not prove that a bridge is reachable or that a login is current.
- Shared mode uses the standard Windows Desktop runtime when present under
  `%LOCALAPPDATA%\Programs\DeepSeek Harness` (0.3.0-rc.2 layout), otherwise
  the pinned 0.2.2-rc.3 runtime. The SDK client remains pinned. Incompatible
  plugins, missing credentials or a timed-out catalog can leave only the
  managed choices. Check the provider in DSH and refresh after changes.
- Disable the switch to block new local launches. Stop any running local
  chats separately. Host-configured gateway routes are not overridden.

## Desktop parity

| Surface | DeepSeek Harness behavior in Zeron |
| --- | --- |
| Model and effort | The pinned official adapter offers Flash and V4 Pro. Minimal maps to DeepSeek's Off; Low, High, and Max are native efforts. Host-configured gateway routes retain their own model and effort validation. Shared routes show recognized effort levels when the provider declares them. The model picker offers provider default or a per-response output cap (2,048 to 32,768 tokens). |
| Composer and skills | Project skills and the configured DSH home's skills are discoverable. Flash accepts supported image attachments; V4 Pro is text-only in the pinned SDK. |
| Streaming and tools | Text, reasoning, tool activity, and known token usage pass through Zeron. Applied tool diffs use the native diff view for the first hunk, with bounded text for additional hunks. Supported local raster attachments appear as previews; missing, corrupt, offloaded or oversized objects preserve the text result. |
| Plan, approvals, and questions | Plan comes from the Zeron control at run start. Permissions stay under Zeron's access policy. A declined or dismissed approval does not grant a tool call. |
| Steering and stop | Pending follow-ups go in at a turn boundary. The pinned SDK queues prompts, not step-boundary interrupts; Stop can shut down the run. Do not report this as Codex/Claude live steering. |
| Sessions and MCP | Resume a saved Zeron chat using its SDK session identity. Zeron mounts host-selected MCP tools. This is not a general import of unrelated DSH web sessions or plugins. |
| Subagents | In-process children appear as named, reopenable transcripts, with nested parent paths. Open a live controllable child to send a message or stop that child without stopping its parent. The controls are backed by a private host-side adapter to DSH's native child service, not a public SDK command. Finished, foreign or unsupported workers do not get controls. |

## Agent Teams

In a DeepSeek chat, open the model menu and choose **Agent Teams (next
message)**. **On** unlocks the SDK's shared team task tools on the next send;
**Off** hides them without deleting tasks or stopping subagents. **Use saved
mode** preserves the SDK session's own selection; new sessions start off.
Choosing a mode doesn't run the model or start workers. Ask the agent to
divide work among teammates and record it on the board. Zeron still applies
the chat's normal approval and workspace policy to tool calls.

Open **Chat Lanes** to see the read-only team board for the current Zeron
runtime. It shows task status, owner, blockers, and overlapping-work
warnings. **Refresh tasks** reads the latest snapshot without prompting the
model. If the runtime has been retired or the device is offline, send
another message after reconnecting; the board is stored by the SDK, not
synced separately by Zeron. Agent Teams share the checkout; path warnings
are not file locks. This does not enable plugin self-install or add a
scheduler.

## Native goals

In a blank, idle DeepSeek chat, open the flag menu to stage **Goal status**,
**Start goal**, **Edit goal**, **Pause goal**, **Resume goal**, or **Clear
goal**. Nothing runs until you press Send. Start and Edit require an
objective. Status uses DSH's native `/goal` command and does not ask the
model. During an active run, use **Stop** first; the menu does not quietly
queue a pause. Stop attempts to save a paused state for an armed goal before shutting down. Starting or resuming a goal lets DSH work through multiple
rounds until it finishes or you stop it. Native compaction is also available
through `/compact`.

These are managed SDK features, not a copy of the official web UI.

## Web search

Use the globe beside the send controls in a DeepSeek chat. Hover to see
whether search is on or off; click to change it for subsequent messages in
that chat. Search is on by default. Turning it off does not disable fetching
a link. The model picker still holds the model and output limit.

## Native slash commands

Type `/` in the composer to discover commands registered by the pinned SDK
for a probe session. The normal Zeron picker is used, and before a command is
sent the sidecar verifies the exact chat's effective command identities.
`/goal` and `/compact` use DSH's native routing and cannot silently become
ordinary model prompts when absent. Plan and permissions stay controlled by
Zeron. Desktop-only commands and arbitrary plugin handlers aren't exposed:
the SDK's public query protocol doesn't dispatch those handlers, and mounting
a provider isn't permission for it to perform arbitrary command side effects.

## Verification

Run the locked SDK contract suite with a local synthetic provider; never use
production credentials to run these tests. See the [harness README](../crates/harness/README.md#deepseek-harness)
for the pinned install and test command. The SDK contract is one layer: before
claiming a desktop workflow is verified, also run engine/desktop tests and
exercise the provider picker, run, approval, Subagents panel, stop, and resume
in a build of the target commit.
