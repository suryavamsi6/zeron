import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
import { createHash, randomUUID } from 'node:crypto';
import { dirname, resolve, join, isAbsolute, relative, sep } from 'node:path';
import { pathToFileURL } from 'node:url';
import { closeSync, constants, fstatSync, lstatSync, openSync, readSync } from 'node:fs';
import { readFile, writeFile, mkdir, mkdtemp, rm, realpath } from 'node:fs/promises';

const VERSION = '0.2.2-rc.3';
const models = new Set(['deepseek-flash', 'deepseek-v4-pro']);
// The `llm-pi-ai` entries the gateway wrote into the web profile, as YAML
// patch lines (empty when there are none, or no profile yet).
async function gatewayRoutes(dshHome) {
  try {
    const text = await readFile(join(dshHome, 'profiles', 'web', 'cordis.patch.yml'), 'utf8');
    return text
      .split(/^(?=- )/m)
      .filter(block => /^- id: llm-pi-ai\b/.test(block))
      .join('');
  } catch {
    return '';
  }
}

// Import only the two provider adapters, never Desktop UI, marketplace,
// permission or agent-loop patches. Leave keys/OAuth records in DSH's store.
async function sharedProviders(home, require) {
  const { parse } = require('yaml');
  const providers = Object.create(null);
  let go, goEntry, sdkGo = false;
  for (const profile of ['web', 'desktop', 'sdk']) {
    const dir = join(home, 'profiles', profile);
    const read = file => readFile(join(dir, file), 'utf8').catch(error => {
      if (error.code !== 'ENOENT') throw error;
      return '';
    });
    const manifest = JSON.parse((await read('package.json')) || '{}');
    const active = manifest.dsh?.profile?.bundles?.includes('dsh-opencode-go');
    if (active && profile === 'sdk') sdkGo = true;
    else if (active) {
      const entry = join(dir, 'node_modules', 'dsh-opencode-go', 'lib', 'index.js');
      if (await read('node_modules/dsh-opencode-go/package.json')) goEntry = pathToFileURL(entry).href;
    }
    const text = await read('cordis.patch.yml');
    for (const block of text.split(/^(?=- )/m)) {
      if (!/^- id: (llm-pi-ai|opencode-go)\s*$/m.test(block)) continue;
      const [row] = parse(block, { maxAliasCount: 10 });
      if (!row?.config || row.disabled) continue;
      // Only normal credential references are portable. Do not materialize
      // inline tokens, arbitrary headers or executable YAML in the overlay.
      if (/(?:^|[,{])"(?:apiKey|headers|authorization|token|password|secret)"\s*:/i.test(JSON.stringify(row.config))) continue;
      if (row.id === 'llm-pi-ai') Object.assign(providers, row.config.providers);
      if (row.id === 'opencode-go' && active) go = row.config;
    }
  }
  const rows = [];
  if (Object.keys(providers).length) rows.push({ id: 'llm-pi-ai', config: { providers } });
  if (goEntry && !sdkGo) rows.push({ insert: [{ id: 'opencode-go', name: goEntry, config: go ?? {} }] });
  if (sdkGo && go) rows.push({ id: 'opencode-go', config: go });
  return rows;
}

const sdkRoot = resolve(process.argv[1].endsWith('shim.mjs') ? process.argv[2] : process.argv[1]);
const testRuntime = process.argv[1].endsWith('shim.mjs') ? process.argv[3] : process.argv[2];
const requests = new Map();
let harness;
let session;
let launch;
let runtimeDirectory;
let startup;
let queue = Promise.resolve();
let closing;
let notifications;
let notificationTask;
let stopped = false;
let armedGoal = false;
let inlineImages = false;
const secrets = new Set();

function send(frame) {
  process.stdout.write(`${JSON.stringify(frame)}\n`);
}

function diagnostic(error) {
  let text = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
  for (const secret of secrets) if (secret.length > 3) text = text.replaceAll(secret, '[redacted]');
  return text.slice(-12000);
}

// Tool images in the pinned SDK's session events are durable attachment
// references, not URLs. Read only verified content-addressed objects in the
// selected DSH home, and never read a tool-supplied path or fetch a URL.
function resultImages(content, home) {
  const images = [];
  let remaining = 4 * 1024 * 1024;
  const extensions = { 'image/png': 'png', 'image/jpeg': 'jpg', 'image/webp': 'webp', 'image/gif': 'gif' };
  const seen = new Set();
  if (!Array.isArray(content)) return images;
  for (const block of content.slice(0, 128)) {
    if (images.length >= 4) break;
    if (block?.type !== 'image' || block.offloaded) continue;
    const ref = block.attachment;
    const hash = typeof ref?.attachmentId === 'string' && /^sha256:([a-f0-9]{64})$/.exec(ref.attachmentId)?.[1];
    const extension = Object.hasOwn(extensions, ref?.mediaType) && extensions[ref.mediaType];
    if (!hash || !extension || seen.has(hash) || !Number.isSafeInteger(ref.bytes) || ref.bytes <= 0 || ref.bytes > remaining
      || !Number.isSafeInteger(ref.width) || !Number.isSafeInteger(ref.height)
      || ref.width <= 0 || ref.height <= 0 || ref.width * ref.height > 16_777_216) continue;
    seen.add(hash);
    let file;
    try {
      const path = join(home, 'attachments', 'v1', 'objects', hash.slice(0, 2), hash);
      if (!lstatSync(path).isFile()) continue;
      // Synchronous bounded reads preserve the sidecar's event/terminal order;
      // nonblocking/no-follow guards also prevent FIFO/symlink races on POSIX.
      file = openSync(path, constants.O_RDONLY | (constants.O_NONBLOCK ?? 0) | (constants.O_NOFOLLOW ?? 0));
      const info = fstatSync(file);
      if (!info.isFile() || info.size !== ref.bytes) continue;
      const bytes = Buffer.alloc(ref.bytes);
      const bytesRead = readSync(file, bytes, 0, bytes.length, 0);
      if (bytesRead !== bytes.length || createHash('sha256').update(bytes).digest('hex') !== hash) continue;
      const label = typeof ref.name === 'string' ? ref.name.split(/[\\/]/).at(-1).slice(0, 120).replace(/[\x00-\x1f\x7f]/g, '') : '';
      const stem = label.replace(/\.[^.]+$/, '') || `image-${images.length + 1}`;
      images.push({ name: `${stem}.${extension}`, dataBase64: bytes.toString('base64') });
      remaining -= bytesRead;
    } catch { /* unavailable/corrupt previews keep the original result text */ }
    finally { if (file !== undefined) closeSync(file); }
  }
  return images;
}

async function hostRequest(method, params, signal) {
  if (stopped || signal?.aborted) return { cancelled: true };
  const id = randomUUID();
  return new Promise(resolveResult => {
    const cancel = () => {
      requests.delete(id);
      send({ type: 'requestCancelled', id });
      resolveResult({ cancelled: true });
    };
    const finish = result => {
      signal?.removeEventListener('abort', cancel);
      requests.delete(id);
      resolveResult(result);
    };
    requests.set(id, finish);
    signal?.addEventListener('abort', cancel, { once: true });
    send({ type: 'request', id, method, params });
  });
}

async function start(config) {
  const [major, minor] = process.versions.node.split('.').map(Number);
  if (major < 24 || major === 24 && minor < 9) throw new Error('DeepSeek SDK requires Node >=24.9');
  if (!isAbsolute(config.dshHome) || !isAbsolute(config.cwd)) throw new Error('Explicit absolute Harness home and workspace are required');
  // A shared home reads Zeron's own credential store, so the provider and the
  // model are whatever that store configures: the official route keeps its two
  // models, and any other route is resolved by DSH's own provider layer.
  const shared = config.sharedHome === true;
  const provider = config.provider ?? 'deepseek-official';
  if (typeof provider !== 'string' || !/^[a-z0-9][a-z0-9-]{0,63}$/.test(provider)) throw new Error('Unsupported DeepSeek provider route');
  if (provider === 'deepseek-official') {
    if (!models.has(config.model)) throw new Error('Unsupported official DeepSeek model');
  } else if (typeof config.model !== 'string' || !/^[\w.:/-]{1,128}$/.test(config.model)) {
    throw new Error('Unsupported model for this provider route');
  }
  inlineImages = provider === 'deepseek-official' && config.model === 'deepseek-flash';
  if (!['supervised', 'auto-accept-edits', 'full-access'].includes(config.access)) throw new Error('Unknown access mode');
  // The store is the authority once it is shared; a fenced run has only the
  // environment to read its key from.
  if (!config.commandsOnly && !shared && provider === 'deepseek-official' && !process.env.DEEPSEEK_API_KEY?.trim()) throw new Error('Set DEEPSEEK_API_KEY before starting DeepSeek Harness');
  // The official adapter and host-selected gateway routes use different
  // effort vocabularies. Keep the gateway's model validation authoritative.
  const efforts = provider === 'deepseek-official'
    ? ['off', 'low', 'high', 'max']
    : ['minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
  if (config.reasoningEffort && !efforts.includes(config.reasoningEffort)) throw new Error('Unsupported DeepSeek reasoning effort');
  if (config.maxTokens !== undefined && (!Number.isSafeInteger(config.maxTokens) || config.maxTokens <= 0)) throw new Error('Invalid maxTokens');
  const require = createRequire(join(sdkRoot, 'package.json'));
  for (const name of ['dsh-sdk-client', 'dsh', 'dsh-sdk-protocol']) {
    const entry = require.resolve(`@deepseek-ai/${name}` + (name === 'dsh' ? '/package.json' : ''));
    const manifest = name === 'dsh' ? entry : resolve(dirname(entry), '..', 'package.json');
    const metadata = JSON.parse(await readFile(manifest, 'utf8'));
    if (metadata.version !== VERSION) throw new Error(`Expected @deepseek-ai/${name}@${VERSION}`);
  }
  const title = config.title === true;
  // The captains row appended below is an invocation-layer override of a plugin
  // row only an installed bundle inserts; cordis drops an override whose id
  // nothing owns with only a warning, so a stamped role in a profile without
  // the bundle would run captainless while the sidecar still reported ready.
  // Refuse before the run boots anything. An ordinary chat never stamps the
  // row, so it never pays for this manifest read.
  if (typeof config.captains === 'object' && config.captains !== null) {
    let bundles;
    try {
      bundles = JSON.parse(await readFile(join(config.dshHome, 'profiles', title ? 'sdk-minimal' : 'sdk', 'package.json'), 'utf8')).dsh?.profile?.bundles;
    } catch { /* a missing or unreadable manifest installs nothing */ }
    if (bundles?.includes?.('zeron-dsh-captains') !== true) throw new Error('the captains bundle is not installed in the sdk profile (zeron-dsh-captains)');
  }
  const { DeepSeekHarness } = await import(pathToFileURL(require.resolve('@deepseek-ai/dsh-sdk-client')).href);
  await mkdir(config.dshHome, { recursive: true, mode: 0o700 });
  runtimeDirectory = await mkdtemp(join(config.dshHome, '.zeron-runtime-'));
  const policyPath = join(runtimeDirectory, 'policy.mjs');
  await writeFile(policyPath, config.policySource, { mode: 0o600 });
  const environmentPath = join(runtimeDirectory, 'environment.mjs');
  await writeFile(environmentPath, config.environmentSource, { mode: 0o600 });
  const { runtimeEnvironment } = await import(pathToFileURL(environmentPath).href);
  const environment = { ...runtimeEnvironment(process.env), DSH_PERMISSION_MODE: config.sandbox };
  if (config.commandsOnly) {
    environment.DEEPSEEK_API_KEY = 'manifest-probe-only';
    environment.DEEPSEEK_BASE_URL = 'http://127.0.0.1:9/anthropic';
  }
  // A title run boots the standalone `sdk-minimal` profile: none of the `sdk`
  // profile's zeron-policy, credentials, plugin, web, or MCP rows exist there
  // to patch, so its per-run patch only switches off the agent tools the
  // profile does have, and the title instructions ride in as the persona.
  if (title && (typeof config.systemPrompt !== 'string' || !config.systemPrompt.trim())) throw new Error('A title run needs a system prompt');
  if (typeof config.systemPrompt === 'string' && config.systemPrompt.trim()) environment.DSH_SYSTEM_PROMPT = config.systemPrompt;
  let patch = title ? [
    { id: 'tool-fs', disabled: true },
    { id: 'tool-working-directory', disabled: true },
    { id: 'terminal-bash', disabled: true },
    { id: 'terminal-pwsh', disabled: true },
    // `terminal-*` are only the PTY backends; the model-facing `bash` tool is
    // `persistent-*`, which stays advertised (and then fails) unless the tool
    // plugins themselves are off.
    { id: 'persistent-bash', disabled: true },
    { id: 'persistent-pwsh', disabled: true },
  ] : [
    // A shared home is the store the gateway writes, watched so a settings
    // change reaches a session already running; a fenced run gets its own file
    // and the account and pi-ai routes stay off.
    shared
      ? { id: 'credentials', disabled: false, config: { path: join(config.dshHome, '.credentials.yaml'), watch: true } }
      : { id: 'credentials', disabled: false, config: { path: join(runtimeDirectory, 'credentials.yaml'), watch: false } },
    ...(shared ? [] : [
      { id: 'deepseek-account', disabled: true },
      { id: 'llm-deepseek-account', disabled: true },
      { id: 'llm-pi-ai', disabled: true },
    ]),
    { id: 'tool-plugin-manager', disabled: true },
    // The chat's "Web search" switch: a patch row's config replaces the base
    // `tool-web` row's whole, so `fetch` and the search budget are restated
    // when the run turns only the search half off.
    ...(config.webSearch === false
      ? [{ id: 'tool-web', config: { search: false, fetch: true, searchTimeoutMs: 60000 } }]
      : []),
    { id: 'approval', config: { policy: 'ask' } },
    { id: 'permission', config: {
      presets: { 'zeron-managed': { sandbox: config.sandbox, approval: 'ask' } },
      defaultPreset: 'zeron-managed',
    } },
    { id: 'sdk-jsonrpc-server', inject: ['sdkAppStartup', 'loader', 'zeronPolicy'] },
    { insert: [{ id: 'zeron-policy', name: pathToFileURL(policyPath).href, config: { access: config.access, captains: config.captains } }] },
  ];
  if (config.localProfile && shared && !title) {
    delete environment.DEEPSEEK_API_KEY;
    delete environment.DEEPSEEK_BASE_URL;
    patch.unshift(...await sharedProviders(config.dshHome, require));
    patch.at(-1).insert[0].config.catalog = join(runtimeDirectory, 'catalog.json');
    if (!config.catalogOnly) {
      patch.at(-1).insert[0].config.catalogProvider = provider;
      patch.at(-1).insert[0].config.catalogModel = config.model;
    }
  }
  if (!title && config.controlSource && config.childControlSource) {
    const controlPath = join(runtimeDirectory, 'control.mjs');
    await writeFile(controlPath, config.controlSource, { mode: 0o600 });
    await writeFile(join(runtimeDirectory, 'child_control.mjs'), config.childControlSource, { mode: 0o600 });
    const slash = config.slashSource ? pathToFileURL(join(runtimeDirectory, 'slash.mjs')).href : undefined;
    if (slash) await writeFile(join(runtimeDirectory, 'slash.mjs'), config.slashSource, { mode: 0o600 });
    const team = config.teamControlSource && !config.commandsOnly && !config.catalogOnly
      ? pathToFileURL(join(runtimeDirectory, 'team_control.mjs')).href
      : undefined;
    if (team) await writeFile(join(runtimeDirectory, 'team_control.mjs'), config.teamControlSource, { mode: 0o600 });
    patch.splice(patch.findIndex(row => row.id === 'sdk-jsonrpc-server'), 1,
      { id: 'sdk-jsonrpc-server', disabled: true });
    patch.push({ insert: [{ id: 'zeron-sdk-control', name: pathToFileURL(controlPath).href,
      config: { root: config.sessionId, slash, team } }] });
  }
  let yaml = patch.map(row => `- ${JSON.stringify(row)}`).join('\n') + '\n';
  const names = new Set();
  for (const [index, mcp] of (title ? [] : (config.mcp ?? [])).entries()) {
    if (!/^[A-Za-z0-9_-]{1,32}$/.test(mcp.name) || names.has(mcp.name)) throw new Error('Invalid or duplicate MCP server name');
    if (!mcp.command) throw new Error('An MCP server needs a command');
    names.add(mcp.name);
    const variable = `ZERON_DEEPSEEK_MCP_SECRET_${index}`;
    environment[variable] = JSON.stringify({
      serverName: mcp.name, transport: 'stdio', command: mcp.command,
      args: mcp.args ?? [], env: mcp.env ?? {}, cwd: config.cwd,
      failOnStartupError: true, startupTimeoutMs: 30000,
    });
    for (const value of Object.values(mcp.env ?? {})) if (value) secrets.add(value);
    yaml += `- insert:\n    - id: zeron-mcp-${index}\n      name: '@deepseek-ai/dsh-mcp-client'\n      config: !!js JSON.parse(process.env.${variable})\n`;
  }
  // The host-stamped Captain role is the invocation layer's override row: it
  // lands after the bundle's own `role: none` row and wins. The start already
  // refused a profile that never installed the bundle, so this id is always
  // one cordis knows.
  if (typeof config.captains === 'object' && config.captains !== null) {
    yaml += `- ${JSON.stringify({ id: 'zeron-captains', config: config.captains })}\n`;
  }
  // The gateway's route registrations (the Providers page's writes) land in
  // the `web` profile; this run's is `sdk`, so a route configured there has
  // no adapter here ("no adapter registered for provider"). Carry the pi-ai
  // entry across: the credential store is shared, the settings are not. A
  // title run keeps its tool switches as the whole patch.
  if (!title && !config.localProfile) yaml += await gatewayRoutes(config.dshHome);
  const patchPath = join(runtimeDirectory, 'cordis.patch.yml');
  await writeFile(patchPath, yaml, { mode: 0o600 });
  for (const [key, value] of Object.entries(environment)) if (/key|token|secret/i.test(key) && value) secrets.add(value);
  let carrier = {};
  if (config.localProfile && config.carrierSource) {
    const file = join(runtimeDirectory, 'carrier.mjs');
    await writeFile(file, config.carrierSource, { mode: 0o600 });
    carrier = await (await import(pathToFileURL(file).href)).resolveCarrier();
  }
  harness = new DeepSeekHarness({
    ...carrier,
    profile: title ? 'sdk-minimal' : 'sdk', dshHome: config.dshHome, cwd: config.cwd, processCwd: config.cwd,
    provider, model: config.model,
    ...(config.reasoningEffort ? { reasoningEffort: config.reasoningEffort } : {}),
    ...(config.maxTokens === undefined ? {} : { maxTokens: config.maxTokens }),
    env: environment, patches: [patchPath], approvalRequests: true,
    ...(testRuntime ? { dshBin: resolve(testRuntime) } : {}),
    onUserQuestion: (request, { signal }) => hostRequest('user-question/ask', request, signal),
    initializeTimeoutMs: 30000,
  });
  harness.client.start();
  harness.client.onRequest(async (method, params) => {
    if (method !== 'approval/request') throw new Error('Unsupported runtime request');
    const result = await hostRequest(method, params);
    return { outcome: result.outcome === 'allowed-once' ? 'allowed-once' : 'rejected' };
  });
  await harness.start();
  if (stopped) return;
  if (config.localProfile && shared) {
    const { setTimeout: delay } = await import('node:timers/promises');
    await writeFile(join(runtimeDirectory, 'catalog.json.ready'), '', { mode: 0o600 });
    let rows;
    // Allow the provider-list deadline plus the exact-metadata budget.
    for (let i = 0; i < 260 && !rows; i++) {
      try { rows = JSON.parse(await readFile(join(runtimeDirectory, 'catalog.json'), 'utf8')); }
      catch { await delay(50); }
    }
    if (!rows) throw new Error('Failed to read the DSH model catalog');
    if (config.catalogOnly) {
      send({ type: 'catalog', rows });
      await close();
      process.stdin.destroy();
      return;
    }
    const route = rows.find(row => row.provider === provider && row.model === config.model);
    if (!route) throw new Error('This local DSH model is unavailable. Refresh the DeepSeek model list.');
    if (config.reasoningEffort && !route.reasoningEfforts?.includes(config.reasoningEffort))
      throw new Error('The local DSH model did not advertise this reasoning setting. Refresh the DeepSeek model list.');
    inlineImages = route.imageInput === true;
  }
  session = config.resume ? await resume(config.sessionId) : harness.session(config.sessionId);
  if (config.commandsOnly) {
    // getWorkingDirectory creates the SDK's scoped agent without a prompt.
    await session.getWorkingDirectory();
    send({ type: 'commands', rows: (await activeCommands()).rows });
    await close();
    process.stdin.destroy();
    return;
  }
  let teamBoard = false;
  let boardDirty = false;
  let boardRead;
  let boardSeq = -2;
  const publishBoard = board => {
    if (!stopped && board?.sessionId === session.id && board.asOfSeq > boardSeq) {
      boardSeq = board.asOfSeq;
      send({ type: 'teamBoard', board });
    }
  };
  const refreshBoard = () => {
    if (stopped || !teamBoard) return;
    boardDirty = true;
    boardRead ??= (async () => {
      while (boardDirty && !stopped) {
        boardDirty = false;
        try {
          publishBoard(await harness.client.request('zeron/teamSnapshot', { sessionId: session.id }, 5000));
        } catch { return; }
      }
    })().finally(() => { boardRead = undefined; if (boardDirty) refreshBoard(); });
  };
  notifications = harness.client.subscribeSessionTree(session.id);
  notificationTask = (async () => {
    for await (const notification of notifications) {
      const { method, params } = notification;
      if (method === 'session.event' && params.sessionId === session.id && params.event?.type === 'goal/change') {
        // Only a create or resume in this process arms continuation. A restored
        // active goal is disarmed, and a child's goal is not the root's.
        const change = params.event.data;
        if (change?.goal?.phase !== 'active') armedGoal = false;
        else if (change.operation === 'create' || change.operation === 'resume') armedGoal = true;
      }
      if (method === 'session.event' && params.sessionId === session.id
          && ['team/mode', 'team/task'].includes(params.event?.type)) refreshBoard();
      if (method === 'session.event' && params.event?.type === 'tool/result') {
        const data = params.event.data;
        const zeronImages = resultImages(data?.message?.content, config.dshHome);
        send({ type: 'notification', method, params: { ...params, zeronImages } });
      } else {
        send({ type: 'notification', ...notification });
      }
    }
  })();
  void notificationTask.catch(error => { if (!stopped) void fail(error); });
  // `sdk-minimal` carries no commands service or permission presets, so a
  // title run has nothing to enforce: the text would reach the model as a
  // prompt instead of routing to `/permission`.
  if (!title) {
    const permission = await session.run('/permission zeron-managed');
    if (permission.finishReason === 'error') throw new Error('Unable to enforce DeepSeek session permissions');
    // Plan mode is the run's, entered before the model ever sees a prompt:
    // the same slash path `session.run` gives `/permission`, so the runtime
    // persists the mode with the session rather than reading it as text.
    if (config.plan === true) {
      const plan = await session.run('/plan');
      if (plan.finishReason === 'error') throw new Error('Unable to enter DeepSeek plan mode');
    } else if (config.resume === true) {
      // Plan mode is stored with the session, so a runtime resumed by a run
      // whose toggle is off starts out still planning. Leave it at start, on
      // the same slash path: `/plan off` succeeds even when the stored session
      // was never in plan mode, so no previous state has to be guessed.
      const plan = await session.run('/plan off');
      if (plan.finishReason === 'error') throw new Error('Unable to leave DeepSeek plan mode');
    }
  }
  const capabilities = !title && config.controlSource
    ? await harness.client.request('zeron/capabilities', {}, 5000).catch(() => null)
    : null;
  teamBoard = capabilities?.teamControl === true;
  if (teamBoard) {
    const selected = config.agentTeams;
    let board;
    try {
      board = typeof selected === 'boolean'
        ? await harness.client.request('zeron/teamSetEnabled', { sessionId: session.id, enabled: selected }, 5000)
        : await harness.client.request('zeron/teamSnapshot', { sessionId: session.id }, 5000);
    } catch {
      if (typeof selected === 'boolean') throw new Error('Could not apply the requested Agent Teams mode; refresh and retry');
    }
    publishBoard(board);
  } else if (typeof config.agentTeams === 'boolean' && !title) {
    throw new Error('Agent Teams is unavailable in this DeepSeek runtime');
  }
  const folder = config.resume && !title ? await resumedFolderNotice(config.cwd) : undefined;
  if (stopped) return;
  send({ type: 'ready', sessionId: session.id, childControl: capabilities?.childControl === true });
  if (folder) send({ type: 'notice', kind: 'workingDirectory', text: folder + '\n\n' });
}

// This RPC can create a session, so never probe before resume succeeds. Its
// result is display-only: keep the host's project, policy and MCP roots intact.
async function resumedFolderNotice(project) {
  try {
    const { cwd } = await harness.client.request('session/working-directory/get', { sessionId: session.id }, 3000);
    if (typeof cwd !== 'string' || !isAbsolute(cwd) || cwd.includes('\0')) return;
    const root = await realpath(project);
    const path = relative(root, cwd);
    const fromProject = relative(project, cwd);
    if (!path || !fromProject) return;
    // Never send an external absolute path (including a different drive) to
    // the chat, or read an external target just to decorate a status message.
    const outside = 'DeepSeek resumed outside the Zeron project. The project has not changed.';
    const external = part => isAbsolute(part) || part === '..' || part.startsWith('..' + sep);
    if (external(path) && external(fromProject)) return outside;
    const local = relative(root, await realpath(cwd));
    if (!local) return;
    if (external(local)) return outside;
    if (local.length > 180 || /[\p{C}`\u2028\u2029]/u.test(local) || [...secrets].some(secret => local.includes(secret)))
      return 'DeepSeek resumed in a project subfolder.';
    return 'DeepSeek resumed in `./' + local.split(sep).join('/') + '`.';
  } catch {
    // Optional metadata only. SDK errors can include paths and stderr.
    return undefined;
  }
}

// The SDK reports a session its store no longer has as `session "<id>" not
// found`. The engine retries a rejected resume exactly once in a fresh
// session, and only when it can read the rejection, so surface that shape.
async function resume(id) {
  try {
    return await harness.resumeSession(id);
  } catch (error) {
    const message = String(error?.message ?? error);
    if (!/session\b[\s\S]*\bnot found/i.test(message)) throw error;
    throw new Error(`session not found: ${id} (${message})`);
  }
}

// A prompt may not type a slash command the run decides for itself. The
// runtime resolves its localized token to the same builtin as the ASCII name
// (`dsh-commands`' `builtin.ts`: `zh: { plan: '计划', permission: '权限' }`), so
// both forms are refused: a guard that knows only `/plan` lets `/计划` through.
function refusesCommand(prompt, names, message) {
  const alternatives = names.map((name) => name.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&')).join('|');
  if (new RegExp(`^\\s*/(?:${alternatives})(?:\\s|$)`, 'u').test(prompt)) throw new Error(message);
}

async function activeCommands() {
  return await harness.client.request('zeron/commands', { sessionId: session.id }, 8000);
}

async function prompt(command) {
  await startup;
  if (stopped) return;
  refusesCommand(command.prompt, ['permission', '权限'], 'Change permissions through Zeron access controls');
  // The same rule for plan: the run's flag is set once, at start, and a
  // prompt that reads the command would otherwise toggle the runtime's mode.
  refusesCommand(command.prompt, ['plan', '计划'], 'Plan mode is set by Zeron when a run starts');
  if (launch.slashSource && !launch.title) {
    const invocation = /^\s*\/([\p{L}][\p{L}\p{N}_-]*)(?:\s|$)/u.exec(command.prompt);
    if (invocation) {
      const { rows, known } = await activeCommands();
      const spelling = invocation[1];
      const item = rows.find(row => row.spellings.includes(spelling));
      // Bare paths and skill/prompt spellings are not necessarily commands.
      // Only reject registered command names and reserved DSH spellings.
      if (!item && (known.includes(spelling) ||
          ['goal', '目标', 'compact', '压缩', 'export', '导出', 'feedback', '反馈'].includes(spelling)))
        throw new Error('This slash command is unavailable in the DeepSeek SDK profile');
      if (item?.name === 'compact' && command.prompt.trim().split(/\s/u).length !== 1)
        throw new Error('/compact does not take an argument');
    }
  }
  const input = [{ type: 'text', text: command.prompt }];
  for (const path of command.attachments ?? []) {
    const extension = path.split('.').at(-1).toLowerCase();
    const mimeType = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', webp: 'image/webp', gif: 'image/gif' }[extension];
    if (!mimeType) continue;
    if (!inlineImages) throw new Error('This DeepSeek model does not support image input');
    const bytes = await readFile(path);
    if (bytes.length > 20 * 1024 * 1024) throw new Error('Image attachment exceeds 20 MiB');
    input.push({ type: 'image', data: bytes.toString('base64'), mimeType });
  }
  const result = await session.run(input);
  if (stopped) return;
  if (result.finishReason === null) throw new Error('SDK activity ended without a terminal outcome');
  await new Promise(resolveDrain => setImmediate(resolveDrain));
  // A native command's direct output stays in the UI and never enters model
  // history, so a state-only command (`/goal`, `/compact`) leaves no assistant
  // message for the transcript. Forward its text once, before the turn ends;
  // a command that started model activity already has that reply in the
  // assistant stream, so its `finalResponse` must not be repeated here.
  const ranCommand = result.events.some(event => event.type === 'command/run');
  const answered = result.events.some(event => event.type === 'assistant/message');
  if (ranCommand && !answered && result.finalResponse.trim() !== '') {
    send({ type: 'notice', text: result.finalResponse });
  }
  send({ type: 'done', sessionId: session.id, finishReason: result.finishReason, finalResponse: result.finalResponse });
}

async function close(pauseGoal = false) {
  closing ??= (async () => {
    stopped = true;
    for (const finish of requests.values()) finish({ cancelled: true });
    // /goal waits through every automatic round. On an explicit interrupt,
    // pause alongside that query rather than queueing behind it. A failing or
    // stalled runtime must never prevent Stop from closing the process.
    if (pauseGoal && armedGoal) {
      let timer;
      try {
        await Promise.race([
          session.run('/goal pause'),
          new Promise(resolve => { timer = setTimeout(resolve, 1000); }),
        ]);
      } catch { /* shutdown still disarms continuation */ }
      finally { clearTimeout(timer); }
    }
    notifications?.close();
    await notificationTask?.catch(() => {});
    if (harness) await harness.close();
    if (runtimeDirectory) await rm(runtimeDirectory, { recursive: true, force: true });
  })();
  return closing;
}

async function fail(error) {
  if (!stopped) send({ type: 'error', message: diagnostic(error) });
  try { await close(); } catch (cleanupError) { send({ type: 'error', message: diagnostic(cleanupError) }); }
  process.exitCode = 1;
  process.stdin.destroy();
}

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
lines.on('line', line => {
  try {
    const command = JSON.parse(line);
    if (command.type === 'childControl') {
      void (async () => {
        try {
          if (!session || stopped) throw new Error('No active DeepSeek chat');
          const result = await harness.client.request('zeron/childControl', {
            sessionId: session.id, childSessionId: command.childSessionId,
            action: command.action, text: command.text,
          }, 8000);
          send({ type: 'childControlResult', id: command.id, result });
        } catch (error) {
          send({ type: 'childControlResult', id: command.id, error: diagnostic(error) });
        }
      })();
    } else if (command.type === 'answer') {
      requests.get(command.id)?.(command.result ?? { cancelled: true });
    } else if (command.type === 'stop') {
      void close(command.pauseGoal === true).then(() => { send({ type: 'stopped' }); process.exit(0); }, fail);
    } else if (command.type === 'start') {
      if (startup) throw new Error('DeepSeek runtime was already started');
      launch = command;
      startup = start(command);
      void startup.catch(fail);
    } else if (command.type === 'prompt') {
      if (!startup) throw new Error('Initialize the DeepSeek SDK before prompting');
      queue = queue.then(() => prompt(command));
      void queue.catch(fail);
    } else throw new Error('Unknown DeepSeek sidecar command');
  } catch (error) { void fail(error); }
});
lines.on('close', () => { if (launch?.catalogOnly || launch?.commandsOnly) return; void close().catch(error => { send({ type: 'error', message: diagnostic(error) }); process.exitCode = 1; }); });
