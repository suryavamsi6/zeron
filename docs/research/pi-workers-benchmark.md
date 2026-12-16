# Pi worker extension benchmark

This is a reproducible protocol and process benchmark, not a leaderboard for
model judgment or security. It exercises real Pi parent and worker processes;
a deterministic loopback OpenAI-compatible endpoint supplies identical file
read tasks and controlled tool calls. No external model or credentials are
used. Comparators are Zeron Pi Workers in standalone mode, published
[`@nijaru/pi-subagents` 0.0.29](https://www.npmjs.com/package/@nijaru/pi-subagents/v/0.0.29)
and the [official Pi example](https://github.com/earendil-works/pi/tree/v1.10.0/packages/coding-agent/examples/extensions/subagent)
shipped with Pi 1.10.0. All ran with Node 24.24.0 on the same Linux cloud
environment with fresh agent directories, the same Node/Pi binaries and mock
delay, randomized trial order, and no concurrent benchmark trials. The sample
role explicitly gets only its native `read` tool, rather than its bundled scout
configuration, to match the intended fixture task.

## Interpretation

The benchmark checks that the parent prompt does not enter child context and
raw file contents do not enter parent context. It verifies tool loading and
returned evidence for a single and a two-worker read, one targeted cancel while a second worker
finishes, and a follow-up that only passes if the worker retains prior private
tool context. The official sample has no persistent handle or per-worker stop
interface, so those cells are untested/unsupported, not failures. Same-process
resume is checked here; restarting the parent, Zeron UI and control-socket
behavior are covered by the separate live harness and engine tests.

Elapsed time is from sending the prompt after Pi RPC `get_state` to observing
settlement with the expected parent answer. Cold parent setup is recorded
separately as `ready_ms`. Standalone manual approval is answered immediately
by the fixture and counted; this **does not estimate a person's response time**
and is not equivalent to the other packages' no-confirmation policy. Raw
incoming HTTP JSON bytes include the model's tools and message history on every
request. They are a context/traffic proxy, **not tokens, billed cost, or model
accuracy**. Different scope, prompt policy and session/report formats have
different payloads by design. Trials include shared-host scheduling variation;
use ranges and results together, not small timing differences as proof of a win.

A separate two-child rendezvous run can hold the first child at the model
endpoint until the second enters or a timeout expires. It establishes whether
the client allows overlap even when ordinary timing varies; don't use that
gated run to estimate latency.

## Run it

Use a Linux machine with Python 3.9+ and Node 22.19+ (install in a disposable environment).
The benchmark itself needs only the Python standard library and local sockets.

```sh
fixture=$(mktemp -d)
npm install --ignore-scripts --no-audit --no-fund --prefix "$fixture/pi" \
  @earendil-works/pi-coding-agent@1.10.0
npm pack --ignore-scripts --pack-destination "$fixture" @nijaru/pi-subagents@0.0.29
mkdir "$fixture/nijaru"
tar -xf "$fixture/nijaru-pi-subagents-0.0.29.tgz" -C "$fixture/nijaru"
pi_modules="$fixture/pi/node_modules"
python3 scripts/benchmark_pi_workers.py \
  --pi "$pi_modules/.bin/pi" \
  --zeron crates/harness/src/pi/zeron-pi-workers \
  --nijaru "$fixture/nijaru/package" \
  --example "$pi_modules/@earendil-works/pi-coding-agent/examples/extensions/subagent" \
  --trials 9 --seed 52 --delay-ms 80 --raw "$fixture/results.jsonl"
```

Optional `--case` and `--package` repeat to select a subset. The raw JSONL
includes per-request byte counts, observed overlap, consent counts and a
failure diagnostic. A run exits nonzero on a failed correctness check.

For the tuned package, use the package in this checkout with
`--zeron-auto --blocking-resume --seed 72`. Verify its recorded
`workers.mjs` SHA-256 using the [summary](pi-workers-benchmark.json). Auto
is an explicit process opt-in, not a change to the package's default
Manual consent. The two commit IDs in the summary are local source provenance
labels, not public checkout instructions. With an archived copy of the
original package (also identified by SHA-256), omit both flags; the recorded
baseline used seed 52 for seven trials and 734 for two. To check the optional wait APIs only, add
`--package zeron --case wait-sequential --case wait-parallel-tools --case wait-batch`.
For a proof of concurrent admission, add `--case parallel --overlap-gate-ms 2200`;
those injected holds invalidate the resulting wall-clock times for comparison.

## Results

Baseline: **90/90** correct. Tuned comparison: **90/90**
correct. Each supported package/scenario ran nine times per phase. The table is
the tuned comparison with Zeron in explicit standalone Auto; P+C means parent
plus child model requests. For complete baseline results and separate readiness
and tool-schema statistics, see the [machine-readable summary](pi-workers-benchmark.json).

| Package | Scenario | Passed | Prompt ms median (min–max) | Requests P+C | Total request kB | Confirmations | Overlapped |
|---|---|---|---|---|---|---|---|
| example | parallel | 9/9 | 997 (926–1302) | 2+4 | 27.6 | 0 | 9/9 |
| example | single | 9/9 | 953 (898–1133) | 2+2 | 21.3 | 0 | — |
| nijaru | cancel | 9/9 | 1552 (1384–1849) | 4+3 | 54.1 | 0 | — |
| nijaru | parallel | 9/9 | 1429 (1369–1577) | 2+4 | 35.4 | 0 | 8/9 |
| nijaru | resume | 9/9 | 2548 (2404–2830) | 3+3 | 42.9 | 0 | — |
| nijaru | single | 9/9 | 1406 (1290–1531) | 2+2 | 27.8 | 0 | — |
| zeron | cancel | 9/9 | 1316 (1186–1429) | 4+3 | 44.2 | 0 | — |
| zeron | parallel | 9/9 | 1222 (1150–1475) | 2+4 | 27.3 | 0 | 9/9 |
| zeron | resume | 9/9 | 1866 (1640–2025) | 3+3 | 34.1 | 0 | — |
| zeron | single | 9/9 | 1159 (1100–1467) | 2+2 | 22.1 | 0 | — |

Against Nijaru, tuned Zeron sent **18–23% less request JSON**
across the four tested scenarios. The official sample remained faster on short
file-read workloads but lacks the individual lifecycle operations checked here.
Nijaru supports broader per-worker tools, and more simultaneous children.
These results do not establish a universal winner.

- **Overlap:** Zeron Manual baseline overlapped **0/9**
  times; tuned Auto overlapped **9/9** in ordinary trials.
  In the separate held-request proof both overlapped **3/3**: the baseline
  could overlap when tasks ran long enough. This is a
  short-workload improvement, not a claim that the old package could never run
  jobs in parallel, or a claim about a person's approval speed.
- **Blocking resume:** Zeron parent requests fell from **4**
  to **3**, and total request data fell **18%**.
  The child still received the original private tool context, and the existing
  worker ID was retained.
- **Join:** grouped wait calls used **3** parent requests,
  versus **5** observed in the sequential-wait fixture or
  **3** when both old single-wait calls were emitted
  in one model response. Grouping avoided extra rounds in the sequential-wait
  fixture. Compared with asking for both single waits in one response, the win is one combined
  tool result, not another saved provider request.

## What the changes address

- **Parallel worker admission:** tuned Manual deliberately serializes the human
  approval flow. Tuned Auto explicitly dispatches independent foreground starts
  in parallel and skips per-worker approval. The two-worker cap is deliberate;
  Nijaru and the official sample can run up to four.
- **Lower orchestration overhead:** cache the standalone executable version
  check for the parent process. Use one grouped wait to read multiple results
  without serial polling, or use blocking resume when work cannot proceed
  without the resumed answer.
- **Scope is not equivalent:** Zeron provides independent coding roles and
  restricts workers to bounded project readers. Nijaru can run explicitly
  selected mutating/custom tools and has broader standalone flexibility.
  The official sample supports parallel and chained runs with little
  lifecycle machinery. None of these comparisons implies OS sandboxing.
- **Native UI is separate:** Pi package behavior was benchmarked without
  a Zeron UI. The native Zeron integration gives its own workers separate
  transcripts and targeted controls. Stock Zeron can execute third-party Pi
  tools, but does not turn their workers into native cards.
- **What isn't measured:** real-model delegation choices or answer quality,
  priced/provider-cached tokens, Windows startup, or how this behaves in
  large projects, with different models, with MCP use, or at four-plus workers.
