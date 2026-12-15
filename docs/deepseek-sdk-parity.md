# DeepSeek SDK parity in Zeron

Baseline: Zeron merge `28f6ec5`, with the managed DSH SDK pinned to
`0.2.2-rc.3`. The optional Windows carrier can use an installed Desktop
runtime; the published `0.3.0-rc.2` protocol and server source were examined
separately. Source inspection is not a Windows integration test.

## Public protocol coverage

The two examined SDK versions have the same eight client requests. The SDK
is not the protocol for the entire DSH Desktop application.

| SDK request | Zeron surface | Important limits |
| --- | --- | --- |
| `initialize` | Starts a scoped agent with model, effort, output cap, workspace and approval policy. | The SDK does not advertise a general model or plugin catalog here. |
| `session/prompt` | Ordinary composer input, through the query entry point. | A running SDK queues root follow-ups at a turn boundary; not Codex/Claude step-boundary steering. |
| `session/query` | Text and supported raster input; native `/goal` and `/compact`. | Plan and permissions remain host controls. Desktop-only and arbitrary plugin commands do not have public SDK dispatch. |
| `session/resume` | Reopens the Zeron chat's saved DSH identity. | No list/import/fork/delete of all DSH sessions; apply the host's plan and permission policy again. |
| `session/wait` | Waits for the root SDK activity to settle. | A raw `idle` event is neither a turn result nor proof that descendants finished. |
| `session/working-directory/get` | Read after resuming an existing session. | Reading an unknown ID can create a session; display only a safe relative path and retain the host workspace. |
| `session/working-directory/set` | DSH has its own sandboxed working-directory tool; no raw host set action. | In the newer SDK, changing cwd also affects workspace-write scope. Never expose unrestricted `/cd` or widen grants. |
| `shutdown` | Stops the root runtime, trying to persist pause for an armed goal. | No public cancel-and-continue or stop-one-child method. |

The newer protocol adds optional prompt/query time zone and a resume
permission preset, not additional methods. The sidecar maps the two incoming
request types (approval and structured question) and six notification types
(question cancellation, session status, durable event, query completion,
child start and child finish). Question cancellation must be matched by the
exact request; only an explicit approval grants access.

## Product capabilities and boundaries

- **Providers, credentials and search:** Keep the opted-in DSH home and
  credential references on-device. Search and HTTP fetch are different
  tool paths. Do not infer supported reasoning, images or context size from
  model names. Do not send a stored key to an unverified custom URL.
- **Skills, tools and content:** Keep composer skills and host-selected MCP
  access explicit. Preserve durable transcripts, resource bounds and text
  fallback for unknown rich content. Never fetch tool-supplied preview URLs.
- **In-process subagents:** A private host extension can use native child
  steering and interruption. Match the active Zeron chat and live child tree;
  don't replace child-stop with parent shutdown. Don't apply the same
  assumptions to external providers and finished children.
- **Agent Teams:** A separate opt-in capability: the SDK base already has the
  team service, task tools and projection. The desktop model menu offers a per-chat root toggle, and the Chat Lanes
  board displays the current saved tasks. Do not conflate Teams,
  individual workers or Zeron Captains.
- **Creator, plugin tooling and scheduling:** Runtime composition is not
  authorization to install code, surface other chats' schedule tasks, or
  bypass approvals. Authoring bundle files is different from installing them.
  Keep plugin installation explicitly user-approved and profile-scoped.
- **Web/Desktop-only UI:** Discover, Connectors, voice, renderer-specific
  commands and session widgets do not appear merely by loading a bundle in the
  SDK. Implement a native UI only against an independently verified contract.

## Test gates

Use the lockfile-pinned runtime and a local synthetic model. Exercise the
composer, native command routing, child identity/stop, cancellation, rich
results, safe resume, and both desktop layouts. A successful Windows compile
or package is not evidence that the independently installed Desktop carrier,
real authentication or packaged UI were exercised.

Sources: [pinned protocol](https://unpkg.com/@deepseek-ai/dsh-sdk-protocol@0.2.2-rc.3/src/types.ts),
[comparison protocol](https://unpkg.com/@deepseek-ai/dsh-sdk-protocol@0.3.0-rc.2/src/types.ts),
[SDK server](https://github.com/deepseek-ai/deepseek-harness/tree/master/packages/sdk/server),
[SDK profile architecture](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md)
and [Zeron DSH integration](deepseek.md).
