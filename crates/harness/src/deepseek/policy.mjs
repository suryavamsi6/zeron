export const name = 'zeron-deepseek-policy';
export const inject = ['tools', 'approval', 'llm'];

const reads = new Set(['read', 'glob', 'grep', 'list', 'ask_user_question', 'captain_drive_read']);
const edits = new Set(['write', 'edit', 'apply_patch', 'captain_drive_write']);

export function assertRoute(options) {
  // The official route runs its two models and nothing else. Any other route
  // is one the host stamped (`ZERON_DEEPSEEK_PROVIDER`, which never rides the
  // wire, so a sender cannot choose it); DSH resolves that route's models and
  // reports an unknown one itself.
  if (options.provider === 'deepseek-official') {
    if (!['deepseek-flash', 'deepseek-v4-pro'].includes(options.model)) {
      throw new Error('Zeron only permits official DeepSeek model routes');
    }
    return;
  }
  if (typeof options.provider !== 'string' || !/^[a-z0-9][a-z0-9-]{0,63}$/.test(options.provider)) {
    throw new Error('Zeron only permits official DeepSeek model routes');
  }
}


const workspaceEdits = new Set(['write', 'edit', 'apply_patch']);
const shells = new Set(['bash', 'persistent-bash', 'persistent-pwsh']);

function normalizeOwnedPath(path) {
  const text = String(path);
  return (process.platform === 'win32' ? text.replace(/\\/g, '/') : text).replace(/^\.\/+/, '');
}

function globRegex(glob) {
  const source = normalizeOwnedPath(glob);
  let out = '';
  for (let i = 0; i < source.length; i += 1) {
    const char = source[i];
    if (char === '*') {
      if (source[i + 1] === '*') {
        if (source[i + 2] === '/') {
          out += '(?:.*/)?';
          i += 2;
        } else {
          out += '.*';
          i += 1;
        }
      } else out += '[^/]*';
    } else if (char === '?') out += '[^/]';
    else out += char.replace(/[|\\{}()[\]^$+?.]/g, '\\$&');
  }
  return new RegExp(`^${out}$`);
}

function patchPaths(input) {
  if (typeof input !== 'string') return [];
  const paths = [];
  let operation;
  let hunkStarted = false;
  const trimEnd = value => value.replace(/\p{White_Space}+$/u, '');
  const trim = value => value.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
  for (const line of trim(input).split(/\r?\n/u)) {
    // dsh-fs-patch trims both ends outside an update, but only the end inside
    // one: a leading space is what makes a quoted header ordinary context.
    const header = operation === 'update' ? trimEnd(line) : trim(line);
    const target = header.startsWith('*** Add File: ') || header.startsWith('*** Update File: ')
      || header.startsWith('*** Delete File: ');
    if (target) {
      const path = header.slice(header.indexOf(': ') + 2);
      paths.push(path);
      operation = header.startsWith('*** Add File: ') ? 'add'
        : header.startsWith('*** Delete File: ') ? 'delete' : 'update';
      hunkStarted = false;
      continue;
    }
    if (operation === 'update' && !hunkStarted && header.startsWith('*** Move to: ')) {
      paths.push(header.slice('*** Move to: '.length));
      continue;
    }
    if (operation === 'update' && (header === '@@' || header.startsWith('@@ '))) hunkStarted = true;
  }
  return paths;
}

function editPaths(exec) {
  const args = exec.arguments;
  if (typeof args !== 'object' || args === null) return [];
  if ((exec.name === 'write' || exec.name === 'edit') && typeof args.file_path === 'string') return [args.file_path];
  if (exec.name === 'apply_patch') return patchPaths(args.input);
  return [];
}

// SUR-206: a crew member's `owns` globs are a hard pre-dispatch gate. Paths
// are session-relative, matching the fs tools' own addressing; absolute or
// parent-traversing paths can never be made safe by comparing glob text, so
// they are outside every crew scope. The member's own report remains the one
// unconditional writeback.
export function ownsDenial(exec, captains) {
  if (captains?.role !== 'crew' || !Array.isArray(captains.owns) || captains.owns.length === 0) return undefined;
  if (shells.has(exec.name)) return `Crew member ${captains.chatId} may not use shell commands outside ownership-checked file tools`;
  if (!workspaceEdits.has(exec.name)) return undefined;
  const paths = editPaths(exec).map(normalizeOwnedPath);
  if (exec.name === 'apply_patch' && typeof exec.arguments?.input === 'string' && paths.length === 0)
    return 'Crew ownership cannot verify the files in this patch';
  if (paths.length === 0) return undefined;
  const report = `reports/${captains.chatId}.md`;
  const globs = captains.owns.filter(glob => typeof glob === 'string' && glob !== '').map(globRegex);
  const outside = paths.find(path => path.startsWith('/') || /^[A-Za-z]:\//.test(path) || path.split('/').includes('..')
    || (path !== report && !globs.some(glob => glob.test(path))));
  return outside === undefined ? undefined
    : `Crew member ${captains.chatId} may not edit ${outside}: outside its owns globs`;
}

export function requiresApproval(access, name) {
  if (!['supervised', 'auto-accept-edits', 'full-access'].includes(access)) {
    throw new Error('Unknown DeepSeek access mode');
  }
  return access !== 'full-access' && !reads.has(name)
    && !(access === 'auto-accept-edits' && edits.has(name));
}

export function apply(ctx, config) {
  requiresApproval(config.access, '');
  ctx.on('llm/stream', (options, next) => {
    assertRoute(options);
    return next();
  });
  const approved = new WeakSet();
  ctx.on('tools/pre-execute', async (exec, next) => {
    const decision = await next();
    if (decision.kind !== 'allow') return decision;
    const outside = ownsDenial(exec, config.captains);
    if (outside !== undefined) return { kind: 'deny', reason: outside };
    if (!requiresApproval(config.access, exec.name)) return decision;
    if (exec.signal.aborted) return { kind: 'cancel' };
    if (!exec.agent) return { kind: 'deny', reason: 'No agent owns this approval' };
    const outcome = await ctx.approval.request({
      agent: exec.agent, toolName: exec.name, callId: exec.callId,
      reason: `Zeron ${config.access}: approve ${exec.name}`,
      signal: exec.signal,
    });
    if (exec.signal.aborted || outcome === 'cancelled') return { kind: 'cancel' };
    if (outcome !== 'allowed-once') return { kind: 'deny', reason: 'Explicit tool approval was not granted' };
    approved.add(exec.token);
    return { kind: 'allow' };
  });
  ctx.tools.guard(exec => ownsDenial(exec, config.captains)
    ?? (requiresApproval(config.access, exec.name) && !approved.has(exec.token)
      ? 'Zeron requires explicit approval for this tool invocation' : undefined));
  if (config.catalog) void publishCatalog(ctx, config.catalog, config.catalogProvider, config.catalogModel).catch(() => {});
  ctx.provide('zeronPolicy', { ready: true });
}

// SDK RPC has no model-list method. Enumerate the actual adapters inside
// this exact SDK process before unblocking the JSON-RPC startup dependency.
async function publishCatalog(ctx, path, selected, model) {
  const { writeFile, access } = await import('node:fs/promises');
  const { setTimeout: delay } = await import('node:timers/promises');
  // Wait for the SDK startup handshake, not a fixed delay: plugin loading
  // can be slow on cold launches and the policy starts before the adapters.
  for (let i = 0; i < 600; i++) {
    try { await access(path + '.ready'); break; }
    catch { if (i === 599) return; await delay(50); }
  }
  const list = await Promise.all(ctx.llm.listProviders().map(async provider => {
    if (selected && selected !== provider.id) return [];
    if (!/^[a-z0-9][a-z0-9-]{0,63}$/.test(provider.id) || provider.id === 'deepseek-official') return [];
    try {
      const models = await Promise.race([ctx.llm.listModels(provider.id), delay(8500, [], { ref: false })]);
      return models.filter(m => (!model || model === m.id) && /^[\w.:/-]{1,128}$/.test(m.id)).map(m => ({
        provider: provider.id, name: String(provider.name ?? provider.id).slice(0, 128),
        model: m.id, label: String(m.name ?? m.id).slice(0, 160),
      }));
    } catch { return []; }
  }));
  const rows = list.flat().slice(0, 2048);
  // The advertised catalog establishes membership. Exact-route metadata
  // establishes capabilities; never infer them from model ids, or serialize
  // arbitrary adapter fields. Limit concurrent lookups and startup cost.
  const effortIds = new Set(['minimal', 'low', 'medium', 'high', 'xhigh', 'max']);
  const signal = AbortSignal.timeout(3500);
  let cursor = 0;
  async function fill() {
    while (!signal.aborted && cursor < rows.length) {
      const row = rows[cursor++];
      try {
        const info = await ctx.llm.resolveModelInfo(row.provider, row.model, signal);
        if (signal.aborted || info.provider !== row.provider || info.id !== row.model) continue;
        row.imageInput = info.inputModalities?.includes('image') === true;
        row.reasoningEfforts = [...new Set(info.reasoning?.efforts.map(effort => effort.id)
          .filter(id => effortIds.has(id)))];
      } catch { /* unavailable exact metadata does not advertise a capability */ }
    }
  }
  await Promise.race([
    Promise.all(Array.from({ length: Math.min(rows.length, 8) }, () => fill())),
    delay(3500, undefined, { ref: false }),
  ]);
  await writeFile(path, JSON.stringify(rows), { mode: 0o600 });
}
