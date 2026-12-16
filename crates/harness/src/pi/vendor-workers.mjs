// Run explicitly, not during a build. Copy raw blobs, never an upstream script.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { deepStrictEqual, ok } from "node:assert/strict";

const repo = "https://github.com/suryavamsi6/pi-role-workers";
const dir = fileURLToPath(new URL("./zeron-pi-workers/", import.meta.url));
const lock = fileURLToPath(new URL("./zeron-pi-workers.lock.json", import.meta.url));
const files = ["workers.mjs", "worker-reader.mjs", "workers.test.mjs", "package.json", "LICENSE", "THIRD_PARTY_NOTICES.md"];
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
const isCommit = sha => typeof sha === "string" && /^[0-9a-f]{40}$/.test(sha);
const args = process.argv.slice(2);
const update = args.length === 3 && args[0] === "--sync";
ok(!args.length || update, "Usage: node vendor-workers.mjs [--sync <local-clone> <full-commit>]");
const commit = update ? args[2] : JSON.parse(readFileSync(lock, "utf8")).commit;
ok(isCommit(commit), "Expected a full Git commit ID");
ok(lstatSync(dir).isDirectory());
function git(...params) {
  return execFileSync("git", ["--no-replace-objects", "-C", args[1], ...params],
    { env: {...process.env, GIT_NO_LAZY_FETCH:"1"}, maxBuffer:1024 * 1024 });
}
if (update) ok(git("cat-file", "-t", commit).toString().trim() === "commit");
function regular(path) {
  try {
    const stat = lstatSync(path);
    ok(stat.isFile() && stat.nlink === 1, "Not a regular file: " + path);
  } catch (err) { if (!update || err.code !== "ENOENT") throw err; }
}
regular(lock);
const blobs = files.map(name => {
  regular(join(dir, name));
  if (!update) return readFileSync(join(dir, name));
  ok(git("ls-tree", commit, "--", name).toString().startsWith("100644 blob "), name);
  return git("cat-file", "blob", commit + ":" + name);
});
const pkg = JSON.parse(blobs[3]);
ok(pkg.name === "pi-role-workers" && /^\d+\.\d+\.\d+$/.test(pkg.version));
const expected = {repository:repo, commit, version:pkg.version,
  sha256:Object.fromEntries(files.map((name, i) => [name, sha256(blobs[i])]))};
if (update) {
  files.forEach((name, i) => writeFileSync(join(dir, name), blobs[i]));
  writeFileSync(lock, JSON.stringify(expected, null, 2) + "\n");
} else {
  deepStrictEqual(JSON.parse(readFileSync(lock, "utf8")), expected, "Vendored Pi Workers have drifted");
}
console.log("Pi Workers", pkg.version, commit, update ? "copied; review the diff before running tests" : "verified");
