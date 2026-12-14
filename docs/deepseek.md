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

## Desktop parity

| Surface | DeepSeek Harness behavior in Zeron |
| --- | --- |
| Model and effort | The pinned official adapter offers Flash and V4 Pro. Minimal maps to DeepSeek's Off; Low, High, and Max are native efforts. Host-configured gateway routes retain their own model and effort validation. |
| Composer and skills | Project skills and the configured DSH home's skills are discoverable. Flash accepts supported image attachments; V4 Pro is text-only in the pinned SDK. |
| Streaming and tools | Text, reasoning, normalized tool activity, text tool results, and known token usage pass through Zeron. Do not assume every DSH tool-result image or rich diff is available in the transcript. |
| Plan, approvals, and questions | Plan comes from the Zeron control at run start. Permissions stay under Zeron's access policy. A declined or dismissed approval does not grant a tool call. |
| Steering and stop | Pending follow-ups go in at a turn boundary. The pinned SDK queues prompts, not step-boundary interrupts; Stop can shut down the run. Do not report this as Codex/Claude live steering. |
| Sessions and MCP | Resume a saved Zeron chat using its SDK session identity. Zeron mounts host-selected MCP tools. This is not a general import of unrelated DSH web sessions or plugins. |
| Subagents | In-process child lifecycle maps to named, reopenable transcripts. Nested names retain their parent path in Zeron's flat Subagents list. The pinned SDK does not offer a general-purpose RPC for directly steering or stopping an arbitrary child. |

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

## Verification

Run the locked SDK contract suite with a local synthetic provider; never use
production credentials to run these tests. See the [harness README](../crates/harness/README.md#deepseek-harness)
for the pinned install and test command. The SDK contract is one layer: before
claiming a desktop workflow is verified, also run engine/desktop tests and
exercise the provider picker, run, approval, Subagents panel, stop, and resume
in a build of the target commit.
