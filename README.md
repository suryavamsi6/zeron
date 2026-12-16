# Zeron Pi Workers

A local Pi package with four read-only roles. Zeron embeds the same source,
so **do not install it separately to use it in Zeron**. No cloud service or
additional npm dependency is required. Workers do make additional provider
requests using your Pi providers.

## Try it in standalone Pi

Install the Git release with Pi 0.85.1 or later:

```sh
pi install git:github.com/suryavamsi6/zeron@pi-workers-v0.2.0
pi list
```

If you're working from a local checkout instead, run this from the repository root:

```sh
pi install ./crates/harness/src/pi/zeron-pi-workers
pi list
```

Keep that directory available: Pi registers a local package path. Start a new
Pi session and try:

> Ask an Explorer to trace how this project discovers models and a Reviewer
> to check the error paths. Do both in parallel. Wait for both results, then
> explain the highest-risk issue with file and line references.

Standalone defaults to one manual confirmation per launch. To let the model
choose when to delegate for one Pi process, explicitly opt in when starting it:

```sh
ZERON_PI_WORKERS_MODE=auto pi
```

In PowerShell, run `$env:ZERON_PI_WORKERS_MODE = 'auto'; pi`, then
`Remove-Item Env:ZERON_PI_WORKERS_MODE` to return the shell to its default.
This setting does not override Zeron's own controls. Auto may issue extra
model requests. It runs independent foreground launches concurrently up to the
same two-worker limit; Manual serializes approval dialogs. For Manual
parallelism after consent, keep the launches in the background.

The parent can call `pi_spawn_agent`
with `role`, `task`, and optional `background` (default true);
`pi_wait_agent` waits for the specified ID, `pi_send_input` sends a follow-up,
and `pi_stop_agent` stops just that worker. In a terminal, `/pi-workers`
lists IDs and statuses; `/pi-workers stop <id>` stops one without a model call.
Join both workers with `pi_wait_agent({ids: [first, second], until: "all"})`.
Use `until: "any"` for the first result or `timeout_seconds` (1–45) for a bounded
wait without cancelling either worker. Remaining jobs continue normally.
For a foreground assignment or a saved-session follow-up that the next step
depends on, use `background: false`. It does not change live steering. A
background result arrives as a follow-up, not a copy
of the worker's intermediate tool logs. A refusal is a refusal, not a fallback
to an unrestricted subprocess.

## Choose models by role (standalone and Zeron)

Create `~/.pi/agent/zeron-pi-workers.json` (Windows:
`%USERPROFILE%\.pi\agent\zeron-pi-workers.json`), or use the directory selected by
`PI_CODING_AGENT_DIR` if set. Use an absolute profile path, not a project path.
Replace these examples with exact provider and model IDs from Pi:

```json
{
  "roles": {
    "Explorer": {"provider": "local", "model": "fast"},
    "Reviewer": {"provider": "openrouter", "model": "vendor/model-id"}
  }
}
```

The file is optional. Missing roles inherit the parent's model; remove a role
to reset it. Names are case sensitive: Explorer, Reviewer, Planner, Worker.
Only `provider` and `model` are accepted, never keys, URLs or permissions.
The same model inherits the parent's supported thinking level; a different
model uses Pi's own effort selection. Settings are read for each new launch
and resume. A saved worker can resume only on its original provider and model.
Malformed settings block launches. An unavailable model fails rather than
silently switching. Workers run without third-party extensions, so a model
available only through an extension may not work.

Choosing a different provider sends that worker's task and any project
content it reads to that provider and can incur separate charges. Manual
approval shows the route; Auto uses these settings without asking each time.

## In Zeron

Under **Settings → Providers → Pi → Native subagents**, enable native workers.
The Pi model's **Delegation** choice is **Manual** by default (confirm each
launch or resume); **Auto** lets Pi decide when independent work merits
delegation without a prompt per launch. Auto isn't a scheduler or a guarantee
that every prompt starts workers. Disabling native workers takes precedence
over the model choice. A separately installed copy of this package stays
inert under Zeron. Other third-party Pi extensions are not managed by this
switch.

| Role | Use it for |
| --- | --- |
| Explorer | Locate files, trace behavior, cite evidence |
| Reviewer | Find regressions, missing tests and actionable defects |
| Worker | Draft a patch or snippet and tests for the parent; never applies or runs them |
| Planner | Outline an implementation, its risks and the tests to run |

Open each worker from **Subagents** for its own transcript. Live Stop and
Steer target only an active worker. Steering takes up to 8,000 UTF-8 bytes
and is queued, not an immediate interruption. To continue a finished worker,
ask the parent to use
`pi_send_input` with its existing ID. This requires a saved parent and child
session, same owner, project, provider and model. A worker stopped by the user
requires renewed confirmation. Reopening a transcript does not itself run
anything. Workers aren't daemons and don't keep running after the host exits.

Zeron binds the live controls to one Pi process at launch. If you use Pi's
own `/reload` or switch sessions inside that process, restart the Pi session
from Zeron to reconnect those controls.

## Boundaries

- At most two concurrent workers, 24 launches per parent process, 24 model
  rounds and ten minutes per run. Parent results are capped at 6,000 characters.
- Only a dedicated reader extension is supplied to each child. It requires
  an active parent read tool. With parent read and Bash, workers get bounded
  read/list/find/grep operations instead of shell access. Without Bash,
  they get only the matching active read/list/find/grep tools. They take relative project
  paths; hidden files, symlinks, selected sensitive paths, and large files are
  deliberately excluded. No shell, edits, nested delegation or MCP servers.
- This is **not an OS sandbox or separate checkout**. Use only trusted Pi
  installations, credentials, providers and project settings. A model provided
  only through a custom extension may be unavailable in a worker; a different
  provider, model, or supported thinking level is not silently substituted.
- Private host launch metadata and live controls do not pass through the
  model's prompt. In standalone Pi there is no Zeron control socket or UI.
