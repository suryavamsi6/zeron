# Vendored Pi Workers

The [standalone project](https://github.com/suryavamsi6/pi-role-workers) owns the package and its tests. See its README for standalone installation, migration from the old Git branches, and per-role models. Zeron users need no separate install. The Rust adapter embeds the two runtime modules locally, even on an offline build.

Zeron defaults to Auto delegation only when native Pi workers are enabled and the chat is eligible. Select Manual in the chat’s Delegation menu to require approval; a saved explicit Manual choice is retained. Settings that never stored a choice adopt Auto. The optional Judge stays off unless explicitly configured in the Pi worker profile.

Do not edit these package files here. After reviewing a new standalone commit, use a full local clone and an explicit 40-character commit ID. From the Zeron repo root:

```sh
cd crates/harness/src/pi
node vendor-workers.mjs --sync /path/to/pi-role-workers FULL_COMMIT_ID
git diff
node vendor-workers.mjs
# Only after reviewing the new source and tests:
node --test zeron-pi-workers/workers.test.mjs
```

The manual sync reads only the listed raw Git blobs, not working-tree files or lifecycle scripts. Commit the snapshot and adjacent lock together. Offline verification checks SHA-256 for drift, not publisher identity. Confirm the commit against the standalone project before importing.
