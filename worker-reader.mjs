// Explicitly attached only to isolated worker processes. Never enable built-in
// tools as a fallback: their path expansion and arbitrary host access differ.
import { constants } from "node:fs";
import { lstat, open, opendir, realpath } from "node:fs/promises";
import path from "node:path";

const MAX_FILE = 1024 * 1024;
const MAX_CHARS = 24 * 1024;
const allowedName = name => !!name && !name.startsWith(".") &&
  !/[\\:\x00-\x1f]/.test(name) && !/[. ]$/.test(name) &&
  !/^(?:con|prn|aux|nul|com\d|lpt\d)(?:\.|$)/i.test(name) &&
  !/^(?:node_modules|target|zeron-pi-workers|models\.json|auth\.json|credentials(?:\.json)?|id_(?:rsa|dsa|ecdsa|ed25519))$|\.(?:pem|key|p12|pfx)$/i.test(name);

async function checked(root, input, privateDir) {
  if (typeof input !== "string" || !input || input.length > 2048 ||
      path.isAbsolute(input) || path.win32.isAbsolute(input)) throw Error("Use a workspace-relative path");
  const parts = input.replaceAll("\\", "/").split("/").filter(p => p !== "." && p !== "");
  let file = root;

  for (const part of parts) {
    if (!allowedName(part)) throw Error("Path is not available to read-only workers");
    file = path.join(file, part);
    if (file === privateDir) throw Error("Pi configuration is unavailable");
    if ((await lstat(file)).isSymbolicLink()) throw Error("Worker cannot follow links");
  }
  if (await realpath(file) !== file) throw Error("Worker cannot follow links or aliases");
  return file;
}

async function readText(file) {
  const before = await lstat(file);
  if (!before.isFile() || before.nlink !== 1 || before.size > MAX_FILE) throw Error("Not a small ordinary file");
  const fd = await open(file, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
  try {
    const after = await fd.stat();
    if (!after.isFile() || after.ino !== before.ino || after.dev !== before.dev ||
        after.nlink !== 1 || after.size > MAX_FILE) throw Error("File changed while opening");
    const buffer = Buffer.alloc(after.size);
    const { bytesRead } = await fd.read(buffer);
    if (buffer.includes(0)) throw Error("Not a text file");
    return buffer.toString("utf8", 0, bytesRead);
  } finally {
    await fd.close();
  }
}

export async function inspectWorkspace(cwd, kind, input, signal) {
  const root = await realpath(cwd);
  if (root === path.parse(root).root) throw Error("A project folder is required");
  const agentDir = process.env.PI_CODING_AGENT_DIR;
  const privateDir = agentDir ? await realpath(agentDir) : null;
  if (privateDir && (privateDir === root || root.startsWith(privateDir + path.sep)))
    throw Error("Pi configuration is not a project");
  const base = await checked(root, input.path ?? ".", privateDir);
  const label = file => path.relative(root, file).split(path.sep).join("/");
  if (kind === "read") {
    const text = await readText(base);
    const start = Math.max(0, (input.offset ?? 1) - 1);
    const excerpt = text.split("\n").slice(start, start + 300).map((s, i) => (start + i + 1) + ": " + s).join("\n");
    return excerpt.length > MAX_CHARS ? excerpt.slice(0, MAX_CHARS) + "\n[truncated]" : excerpt;
  }
  const results = [];
  const pattern = input.pattern?.toLowerCase();
  if (kind !== "ls" && !pattern) throw Error("Supply a literal search string");
  let entries = 0, bytes = 0;
  const dirs = [base];
  while (dirs.length) {
    let dir;
    try { dir = await checked(root, label(dirs.shift()) || ".", privateDir); }
    catch { continue; }
    for await (const entry of await opendir(dir)) {
      signal?.throwIfAborted();
      if (++entries > 4000 || results.length >= 100 || bytes >= 16 * MAX_FILE) {
        return results.join("\n").slice(0, MAX_CHARS) + "\n[search budget reached; narrow the path]";
      }
      if (!allowedName(entry.name) || (!entry.isFile() && !entry.isDirectory())) continue;
      const file = path.join(dir, entry.name);
      if (file === privateDir) continue;
      if (kind === "ls") {
        results.push(entry.name + (entry.isDirectory() ? "/" : ""));
      } else if (entry.isDirectory()) {
        dirs.push(file);
      } else if (kind === "find") {
        if (label(file).toLowerCase().includes(pattern)) results.push(label(file));
      } else if (kind === "grep") {
        let text;
        try { text = await readText(await checked(root, label(file), privateDir)); }
        catch { continue; } // Unavailable, large or non-text files.
        bytes += Buffer.byteLength(text);
        let n = 0;
        for (const line of text.split("\n")) {
          n++;
          if (!line.toLowerCase().includes(pattern)) continue;
          results.push(label(file) + ":" + n + ": " + line.slice(0, 320));
          if (results.length >= 100) break;
        }
      }
    }
  }
  return results.join("\n").slice(0, MAX_CHARS) || "(no results)";
}

export default function reader(pi) {
  const available = new Set((process.env.ZERON_PI_READER_TOOLS ?? "").split(","));
  const descriptions = {
    read: "Read a project text file, optionally from a one-based line offset. Max 300 lines.",
    ls: "List a project directory.",
    find: "Find project files by case-insensitive literal substring of the file path (not a glob).",
    grep: "Search project text files under a directory for a case-insensitive literal substring (not regex).",
  };
  for (const [kind, description] of Object.entries(descriptions)) {
    if (!available.has("worker_" + kind)) continue;
    const properties = {path: {type: "string", description: "Relative to workspace; no links, hidden files, or parent traversal."}};
    const required = [];
    if (kind === "read") {
      required.push("path");
      properties.offset = {type: "integer", minimum: 1};
    } else if (kind !== "ls") {
      required.push("pattern");
      properties.pattern = {type: "string", minLength: 1, maxLength: 256};
    }
    pi.registerTool({
      name: "worker_" + kind, label: "Worker " + kind, description,
      parameters: {type: "object", properties, required, additionalProperties: false},
      async execute(_id, input, signal, _update, ctx) {
        const text = await inspectWorkspace(ctx.cwd, kind, input, signal);
        return {content: [{type: "text", text}], details: {}};
      },
    });
  }
}
