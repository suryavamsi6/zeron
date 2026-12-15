import assert from 'node:assert/strict';
import { test } from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { apply, requiresApproval, assertRoute } from '../src/deepseek/policy.mjs';
import { runtimeEnvironment, trustedToolEnvironment } from '../src/deepseek/environment.mjs';

const sdkRoot = process.env.ZERON_DEEPSEEK_SDK_DIR;
assert.ok(sdkRoot, 'Set ZERON_DEEPSEEK_SDK_DIR to the installed pinned npm prefix');
const here = fileURLToPath(new URL('.', import.meta.url));
const shim = resolve(here, '../src/deepseek/shim.mjs');
const fixture = resolve(here, 'fixtures/deepseek-runtime.mjs');
const policySource = await readFile(resolve(here, '../src/deepseek/policy.mjs'), 'utf8');
const environmentSource = await readFile(resolve(here, '../src/deepseek/environment.mjs'), 'utf8');
const controlSource = await readFile(resolve(here, '../src/deepseek/control.mjs'), 'utf8');
const childControlSource = await readFile(resolve(here, '../src/deepseek/child_control.mjs'), 'utf8');

// The runtime resolves a builtin's localized token to the same command its
// English name reaches, so the guard's cases are the catalog's, read from the
// same installed package the sidecar boots: a token a new locale adds lands
// in these lists without this file changing.
const sdkRequire = createRequire(join(sdkRoot, 'package.json'));
const { builtinCommandTokens } = await import(pathToFileURL(sdkRequire.resolve('@deepseek-ai/dsh-commands/builtin')).href);
function builtinTokens(command) {
  const tokens = new Set([command]);
  for (const locale of Object.values(builtinCommandTokens)) {
    if (typeof locale?.[command] === 'string') tokens.add(locale[command]);
  }
  return [...tokens];
}
const planTokens = builtinTokens('plan');
const permissionTokens = builtinTokens('permission');
const slashPrompts = (tokens, argument) => tokens.flatMap(token => [`/${token}`, `/${token} ${argument}`]);

async function runtime(t, options = {}) {
  const home = options.home ?? await mkdtemp(join(tmpdir(), 'zeron-deepseek-test-'));
  const cwd = join(home, 'workspace');
  await mkdir(cwd, { recursive: true });
  // The sidecar hands its child a filtered environment, so a test that wants
  // the fake peer to fail `/plan` leaves a file where that peer can read it.
  if (options.failPlan) await writeFile(join(home, 'plan-fails'), '');
  if (options.failPlanOff) await writeFile(join(home, 'plan-off-fails'), '');
  const args = (options.catalogOnly || options.launch?.commandsOnly) ? ['--input-type=module', '-e', await readFile(shim, 'utf8'), sdkRoot] : [shim, sdkRoot, ...(options.realRuntime ? [] : [fixture])];
  const child = spawn(process.execPath, args, {
    cwd,
    env: { PATH: process.env.PATH, HOME: home, SystemRoot: process.env.SystemRoot,
      DEEPSEEK_API_KEY: 'synthetic-not-live', DEEPSEEK_BASE_URL: options.baseURL ?? 'http://127.0.0.1:9/anthropic' },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const frames = [];
  const seen = [];
  const waiters = [];
  let stderr = '';
  child.stderr.on('data', value => { stderr += value; });
  const exited = new Promise(resolveExit => child.once('exit', (code, signal) => resolveExit({ code, signal })));
  createInterface({ input: child.stdout }).on('line', line => {
    const frame = JSON.parse(line);
    frames.push(frame);
    seen.push(frame.type);
    for (const check of [...waiters]) check();
  });
  function next(type, method) {
    return new Promise((resolveFrame, reject) => {
      const timer = setTimeout(() => { cleanup(); reject(new Error(`Timeout waiting for ${method ?? type}: ${stderr}; ${JSON.stringify(frames)}`)); }, 15000);
      function cleanup() { clearTimeout(timer); const i = waiters.indexOf(check); if (i >= 0) waiters.splice(i, 1); }
      function check() {
        const index = frames.findIndex(f => f.type === type && (!method || f.method === method));
        if (index < 0) {
          const failure = frames.find(f => f.type === 'error');
          if (failure && type !== 'error') { cleanup(); reject(new Error(failure.message)); }
          return;
        }
        const [frame] = frames.splice(index, 1);
        cleanup();
        resolveFrame(frame);
      }
      waiters.push(check);
      check();
    });
  }
  let tearingDown = false;
  child.stdin.on('error', error => {
    if (!tearingDown || error.code !== 'EPIPE') throw error;
  });
  const send = command => child.stdin.write(`${JSON.stringify(command)}\n`);
  t.after(async () => {
    tearingDown = true;
    if (child.exitCode === null && child.signalCode === null && child.stdin.writable
        && !child.stdin.writableEnded) send({ type: 'stop' });
    const deadline = setTimeout(() => child.kill('SIGKILL'), 2000);
    await exited;
    clearTimeout(deadline);
    if (!options.home) await rm(home, { recursive: true, force: true });
  });
  send({ type: 'start', dshHome: home, cwd, model: options.model ?? 'deepseek-flash', access: 'supervised', sandbox: 'workspace-write', sessionId: options.sessionId ?? 'session-1', resume: options.resume ?? false, policySource, environmentSource,
    ...(options.nativeControl ? { controlSource, childControlSource } : {}),
    ...(options.launch ?? {}),
    ...(options.localProfile ? { localProfile: true, sharedHome: true, provider: options.provider, catalogOnly: options.catalogOnly, carrierSource: await readFile(resolve(here, '../src/deepseek/carrier.mjs'), 'utf8') } : {}),
    ...(options.reasoningEffort ? { reasoningEffort: options.reasoningEffort } : {}),
    ...(options.plan === true ? { plan: true } : {}),
    ...(options.maxTokens !== undefined ? { maxTokens: options.maxTokens } : {}),
    ...(options.webSearch !== undefined ? { webSearch: options.webSearch } : {}),
    ...(options.title ? { title: true, systemPrompt: options.systemPrompt } : {}) });
  if (options.catalogOnly || options.launch?.commandsOnly) child.stdin.end();
  return { home, send, next, frames, seen, exited };
}

const childPrompt = 'Reply CHILD_OK without using tools.';

async function mockModel(t, { spawnChild = false, toolCalls = [], plan } = {}) {
  const requests = [];
  const server = createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const body = Buffer.concat(chunks);
    // The runtime uploads prompt images through the Files API before the
    // messages call references their ids; a file object echoing the submitted
    // byte count is all an upload needs back.
    if (request.url.endsWith('/files')) {
      const form = body.toString('latin1');
      const start = form.indexOf('\r\n\r\n', form.indexOf('name="file"')) + 4;
      const bytes = form.indexOf('\r\n--', start) - start;
      requests.push({ path: request.url, bytes, key: request.headers['x-api-key'] });
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ id: 'file-mock', type: 'file', filename: 'a.png',
        mime_type: 'image/png', size_bytes: bytes, created_at: '2026-11-18T00:00:00.000Z' }));
      return;
    }
    const input = JSON.parse(body.toString());
    requests.push({ path: request.url, input, key: request.headers['x-api-key'] });
    const scripted = plan && await plan(input);
    response.writeHead(200, { 'content-type': 'text/event-stream' });
    const event = (type, data) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
    event('message_start', { message: { id: 'msg-mock', type: 'message', role: 'assistant', model: input.model,
      content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 10, output_tokens: 0 } } });
    const spawn = spawnChild && requests.length === 1 && input.tools?.some(tool => tool.name === 'subagent');
    const requestIndex = requests.filter(request => request.input).length - 1;
    const tool = toolCalls[requestIndex];
    if (tool && input.tools?.some(row => row.name === tool.name)) {
      event('content_block_start', { index: 0, content_block: { type: 'tool_use', id: `toolu_rich_${requestIndex}`, name: tool.name, input: {} } });
      event('content_block_delta', { index: 0, delta: { type: 'input_json_delta', partial_json: JSON.stringify(tool.input) } });
    } else if (spawn) {
      event('content_block_start', { index: 0, content_block: { type: 'tool_use', id: 'toolu_child', name: 'subagent', input: {} } });
      event('content_block_delta', { index: 0, delta: { type: 'input_json_delta', partial_json: JSON.stringify({
        name: 'fixture-check', description: 'Check the demo fixture', prompt: childPrompt,
      }) } });
    } else {
      // The parent's next step can race the child's first request.
      const child = spawnChild && input.messages.some(message =>
        message.role === 'user' && Array.isArray(message.content) && message.content.some(block => block.text === childPrompt));
      const text = child ? 'CHILD_OK' : 'SDK_RUNTIME_OK';
      if (scripted?.tool) {
      event('content_block_start', {index:0, content_block:{type:'tool_use',id:scripted.id,name:scripted.tool,input:{}}});
      event('content_block_delta', {index:0,delta:{type:'input_json_delta',partial_json:JSON.stringify(scripted.args)}});
      event('content_block_stop',{index:0});
      event('message_delta',{delta:{stop_reason:'tool_use',stop_sequence:null},usage:{output_tokens:4}});
      event('message_stop',{});
      response.end();
      return;
    }
    event('content_block_start', { index: 0, content_block: { type: 'text', text: '' } });
      event('content_block_delta', { index: 0, delta: { type: 'text_delta', text } });
    }
    event('content_block_stop', { index: 0 });
    event('message_delta', { delta: { stop_reason: spawn || tool ? 'tool_use' : 'end_turn', stop_sequence: null }, usage: { output_tokens: 3 } });
    event('message_stop', {});
    response.end();
  });
  await new Promise(resolveListen => server.listen(0, '127.0.0.1', resolveListen));
  t.after(() => new Promise(resolveClose => { server.closeAllConnections(); server.close(resolveClose); }));
  return { requests, baseURL: `http://127.0.0.1:${server.address().port}/anthropic` };
}

test('actual SDK initializes, preserves ordered events, and settles two turns', async t => {
  const peer = await runtime(t);
  assert.equal((await peer.next('ready')).sessionId, 'session-1');
  for (const prompt of ['first', 'second']) {
    peer.send({ type: 'prompt', prompt });
    const done = await peer.next('done');
    assert.equal(done.finishReason, 'completed');
    assert.equal(done.finalResponse, `reply:${prompt}`);
  }
  const methods = peer.frames.filter(f => f.type === 'notification').map(f => f.method);
  assert.ok(methods.includes('session.event'));
  assert.ok(methods.includes('session.status'));
});

test('published runtime boots mandatory policy and managed permissions without model I/O', async t => {
  const peer = await runtime(t, { realRuntime: true });
  await peer.next('ready');
  peer.send({ type: 'stop' });
  await peer.next('stopped');
  assert.equal((await peer.exited).code, 0);
});

test('actual SDK and runtime complete a turn through a loopback-only mock model', async t => {
  const { requests, baseURL } = await mockModel(t);
  const peer = await runtime(t, { realRuntime: true, baseURL });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'Return the mock marker' });
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  assert.equal(requests.length, 1);
  assert.equal(requests[0].path, '/anthropic/v1/messages');
  assert.equal(requests[0].input.model, 'deepseek-flash');
  assert.equal(requests[0].key, 'synthetic-not-live');
  peer.send({ type: 'stop' });
  await peer.next('stopped');
});

test('the Web search switch removes only web_search from a resumed SDK session', async t => {
  const home = await mkdtemp(join(tmpdir(), 'zeron-deepseek-search-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const { requests, baseURL } = await mockModel(t);
  for (const [index, webSearch] of [undefined, false, true].entries()) {
    const peer = await runtime(t, { home, realRuntime: true, baseURL, resume: index > 0, webSearch });
    await peer.next('ready');
    peer.send({ type: 'prompt', prompt: 'Describe the available tools' });
    assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
    const tools = requests.at(-1).input.tools.map(tool => tool.name);
    assert.equal(tools.includes('web_search'), webSearch !== false);
    assert.equal(tools.includes('web_fetch'), true);
    peer.send({ type: 'stop' });
    await peer.next('stopped');
    assert.equal((await peer.exited).code, 0);
  }
});

test('the official route sends reasoning off as disabled thinking', async t => {
  const { requests, baseURL } = await mockModel(t);
  const peer = await runtime(t, { realRuntime: true, baseURL, reasoningEffort: 'off' });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'Answer without reasoning' });
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  assert.equal(requests[0].input.thinking?.type, 'disabled');
});

test('actual SDK forwards applied diff metadata and verified tool image bytes', async t => {
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
  const { baseURL } = await mockModel(t, { toolCalls: [
    { name: 'write', input: { file_path: 'new.txt', content: 'new text' } },
    { name: 'read_image', input: { file_path: 'source.png' } },
  ] });
  const peer = await runtime(t, { realRuntime: true, baseURL });
  await writeFile(join(peer.home, 'workspace', 'source.png'), png);
  await writeFile(join(peer.home, 'workspace', 'new.txt'), 'old text');
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'Write new.txt and read source.png' });
  for (let index = 0; index < 2; index++) {
    const approval = await peer.next('request');
    assert.equal(approval.method, 'approval/request');
    peer.send({ type: 'answer', id: approval.id, result: { outcome: 'allowed-once' } });
  }
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  const results = peer.frames.filter(f => f.params?.event?.type === 'tool/result');
  const write = results.find(f => f.params.event.data.message.toolCallId === 'toolu_rich_0');
  assert.deepEqual(write?.params.event.data.meta.diffs, [{ path: join(peer.home, 'workspace', 'new.txt'), oldText: 'old text', newText: 'new text' }]);
  const read = results.find(f => f.params.event.data.message.toolCallId === 'toolu_rich_1');
  assert.equal(read?.params.event.data.message.content.some(block => block.type === 'image' && block.attachment?.attachmentId?.startsWith('sha256:')), true, JSON.stringify(read?.params.event.data));
  assert.equal(read.params.zeronImages.length, 1);
  assert.equal(read.params.zeronImages[0].name, 'source.png');
  assert.equal(Buffer.from(read.params.zeronImages[0].dataBase64, 'base64').subarray(1, 4).toString(), 'PNG');
});

test('corrupt DeepSeek tool images do not become previews and retain text', async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'bad-tool-image' });
  await peer.next('done');
  const result = peer.frames.find(f => f.params?.event?.type === 'tool/result');
  assert.deepEqual(result?.params.zeronImages, []);
  assert.equal(result.params.event.data.message.content[0].text, 'Fallback');
});

test('published SDK forwards a supervised subagent descriptor, transcript and completion to its parent', async t => {
  const { requests, baseURL } = await mockModel(t, { spawnChild: true });
  const peer = await runtime(t, { realRuntime: true, baseURL });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'Ask a child to check the demo fixture.' });
  const approval = await peer.next('request');
  assert.equal(approval.method, 'approval/request');
  assert.equal(approval.params.sessionId, 'session-1');
  assert.equal(approval.params.toolName, 'subagent');
  assert.equal(approval.params.callId, 'toolu_child');
  peer.send({ type: 'answer', id: approval.id, result: { outcome: 'allowed-once' } });

  // A background child may still be working when the parent's turn settles.
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  const finished = await peer.next('notification', 'subagent.finished');
  const starts = peer.frames.filter(f => f.method === 'subagent.started');
  assert.equal(starts.length, 1);
  const { parentSessionId, childSessionId } = starts[0].params;
  assert.equal(parentSessionId, 'session-1');
  assert.ok(childSessionId && childSessionId !== parentSessionId);
  const events = peer.frames.filter(f => f.method === 'session.event' && f.params.sessionId === childSessionId)
    .map(f => f.params.event);
  const descriptor = events.find(event => event.type === 'subagent/descriptor');
  assert.ok(descriptor, 'expected the child descriptor on its own session');
  assert.equal(descriptor.data.label, 'Check the demo fixture');
  assert.equal(descriptor.data.agentModel, 'deepseek-flash');
  const reply = events.find(event => event.type === 'assistant/message');
  assert.ok(reply, 'expected the child transcript on its own session');
  assert.deepEqual(reply.data.message.content, [{ type: 'text', text: 'CHILD_OK' }]);
  assert.equal(finished.params.parentSessionId, parentSessionId);
  assert.equal(finished.params.childSessionId, childSessionId);
  assert.equal(finished.params.status, 'ok');
  assert.equal(finished.params.stopReason, 'completed');
  assert.deepEqual(finished.params.lastAssistantMessage, reply.data.message.content);
  assert.ok(requests.every(r => r.key === 'synthetic-not-live' && r.path === '/anthropic/v1/messages'));
});

test('DeepSeek output token limit reaches the provider on every turn of a chat', async t => {
  const { requests, baseURL } = await mockModel(t);
  const peer = await runtime(t, { realRuntime: true, baseURL, maxTokens: 4096 });
  await peer.next('ready');
  for (const prompt of ['Return the marker', 'Repeat the marker']) {
    peer.send({ type: 'prompt', prompt });
    assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  }
  const turns = requests.filter(request => request.path.endsWith('/messages'));
  assert.deepEqual(turns.map(turn => turn.input.max_tokens), [4096, 4096]);
  const usage = peer.frames.filter(f => f.method === 'session.event' && f.params.event.type === 'assistant/message')
    .map(f => f.params.event.data.usage);
  assert.deepEqual(usage.map(u => [u.inputTokens, u.outputTokens]), [[10, 3], [10, 3]]);
});

test('a title run boots sdk-minimal with no tools, the title system prompt, and the token cap', async t => {
  const { requests, baseURL } = await mockModel(t);
  const peer = await runtime(t, { realRuntime: true, baseURL, title: true, systemPrompt: 'TITLE_SYS', maxTokens: 32 });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'Title this session' });
  assert.equal((await peer.next('done')).finishReason, 'completed');
  const messages = requests.filter(r => r.path.endsWith('/messages'));
  assert.equal(messages.length, 1);
  assert.ok(!messages[0].input.tools?.length, `title run offered tools: ${JSON.stringify(messages[0].input.tools)}`);
  const system = typeof messages[0].input.system === 'string' ? messages[0].input.system : JSON.stringify(messages[0].input.system);
  assert.match(system, /TITLE_SYS/);
  assert.equal(messages[0].input.max_tokens, 32);
  peer.send({ type: 'stop' });
  await peer.next('stopped');
});

test('a mixed-attachment prompt sends deepseek-flash exactly the image', async t => {
  const { requests, baseURL } = await mockModel(t);
  const dir = await mkdtemp(join(tmpdir(), 'zeron-deepseek-attach-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
  await writeFile(join(dir, 'a.png'), png);
  await writeFile(join(dir, 'report.pdf'), '%PDF-1.4\n');
  const peer = await runtime(t, { realRuntime: true, baseURL });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'look at these', attachments: [join(dir, 'report.pdf'), join(dir, 'a.png')] });
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  assert.equal(requests.filter(r => r.path.endsWith('/files')).length, 1);
  const message = requests.find(r => r.path.endsWith('/messages'));
  const blocks = message.input.messages.flatMap(m => Array.isArray(m.content) ? m.content : []);
  const images = blocks.filter(block => block.type === 'image');
  assert.equal(images.length, 1);
  assert.equal(images[0].source.file_id, 'file-mock');
});

test('a prompt carrying only a non-image attachment runs on deepseek-v4-pro', async t => {
  const { requests, baseURL } = await mockModel(t);
  const dir = await mkdtemp(join(tmpdir(), 'zeron-deepseek-attach-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const pdf = join(dir, 'report.pdf');
  await writeFile(pdf, '%PDF-1.4\n');
  const peer = await runtime(t, { realRuntime: true, baseURL, model: 'deepseek-v4-pro' });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'look at this', attachments: [pdf] });
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  assert.equal(requests.length, 1);
  const blocks = requests[0].input.messages.flatMap(m => Array.isArray(m.content) ? m.content : []);
  assert.ok(!blocks.some(block => block.type === 'image'));
});

test('an image attachment on deepseek-v4-pro is refused', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'zeron-deepseek-attach-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const png = join(dir, 'a.png');
  await writeFile(png, Buffer.from('89504e470d0a1a0a', 'hex'));
  const peer = await runtime(t, { model: 'deepseek-v4-pro' });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'look', attachments: [png] });
  const error = await peer.next('error');
  assert.match(error.message, /does not support image input/);
  assert.equal((await peer.exited).code, 1);
});

test('a resume of an unknown session surfaces session not found', async t => {
  const peer = await runtime(t, { sessionId: 'unknown-session', resume: true });
  const error = await peer.next('error');
  assert.match(error.message, /session not found/);
  assert.match(error.message, /unknown-session/);
  assert.equal((await peer.exited).code, 1);
  assert.ok(!peer.frames.some(f => f.type === 'ready'));
});

test('actual SDK forwards approvals and denies dismissal', async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'approval' });
  const question = await peer.next('request');
  assert.equal(question.method, 'approval/request');
  peer.send({ type: 'answer', id: question.id, result: { cancelled: true } });
  await peer.next('done');
  assert.ok(peer.frames.some(f => f.params?.event?.type === 'tool/result' && f.params.event.data.message.isError));
});

test('SDK withdrawal uses the same private id and a late answer cannot reach another question', async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'question-cancel' });
  const requests = [await peer.next('request'), await peer.next('request')];
  const old = requests.find(q => q.params.requestId === 'old');
  const live = requests.find(q => q.params.requestId === 'live');
  assert.notEqual(old.id, live.id);
  const answer = (id, custom) => peer.send({ type: 'answer', id, result: { answers: [{ id: 'choice', selected: [], custom }] } });
  answer(live.id, 'live');
  assert.equal((await peer.next('requestCancelled')).id, old.id);
  const next = await peer.next('request');
  assert.equal(next.params.requestId, 'new');
  answer(old.id, 'stale');
  answer(next.id, 'new');
  assert.equal((await peer.next('done')).finalResponse, 'reply:question-cancel');
});

test('actual SDK answers native structured questions', async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'question' });
  const question = await peer.next('request');
  assert.equal(question.method, 'user-question/ask');
  peer.send({ type: 'answer', id: question.id, result: { answers: [{ id: 'choice', selected: ['B'] }] } });
  assert.equal((await peer.next('done')).finalResponse, 'reply:question');
});

test('actual SDK stops by shutdown and resumes the saved identity in a fresh runtime', async t => {
  const home = await mkdtemp(join(tmpdir(), 'zeron-deepseek-resume-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  // The first run is in plan mode, and the runtime stores that mode with the
  // session, so the resumed run starts out still planning.
  const first = await runtime(t, { home, sessionId: 'saved', plan: true });
  await first.next('ready');
  first.send({ type: 'prompt', prompt: 'wait-for-stop' });
  while (!(await first.next('notification')).params?.event?.type?.includes('turn/start')) {}
  first.send({ type: 'stop' });
  await first.next('stopped');
  assert.equal((await first.exited).code, 0);
  assert.ok(!first.frames.some(f => f.type === 'done'));
  const second = await runtime(t, { home, sessionId: 'saved', resume: true });
  await second.next('ready');
  const command = id => String(id).startsWith('plan-off-') ? '/plan off'
    : String(id).startsWith('plan-') ? '/plan'
    : String(id).startsWith('permission-') ? '/permission' : String(id);
  const commands = second.frames
    .filter(f => f.type === 'notification' && f.params?.event?.type === 'command/run')
    .map(f => command(f.params.event.data.commandId));
  assert.deepEqual(commands, ['/permission', '/plan off'],
    'a resume that runs with the plan toggle off leaves the stored plan mode');
  second.send({ type: 'prompt', prompt: 'continued' });
  assert.equal((await second.next('done')).finalResponse, 'reply:continued');
  const leaveAt = second.frames.findIndex(f => f.type === 'notification' && command(f.params?.event?.data?.commandId) === '/plan off');
  const promptAt = second.frames.findIndex(f => f.type === 'notification' && f.params?.event?.type === 'turn/start');
  assert.ok(leaveAt >= 0 && promptAt >= 0 && leaveAt < promptAt,
    'plan mode is left before the prompt reaches the model');
});

test('published SDK resumes in its persisted subfolder without changing the project or sending a prompt', async t => {
  const home = await mkdtemp(join(tmpdir(), 'zeron-deepseek-cwd-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const { requests, baseURL } = await mockModel(t, { toolCalls: [
    { name: 'working_directory', input: { cd: 'nested folder' } },
  ] });
  const options = { home, realRuntime: true, nativeControl: true, baseURL };
  const first = await runtime(t, options);
  await mkdir(join(home, 'workspace', 'nested folder'));
  await first.next('ready');
  first.send({ type: 'prompt', prompt: 'Change working directory' });
  const approval = await first.next('request');
  assert.equal(approval.params.toolName, 'working_directory');
  first.send({ type: 'answer', id: approval.id, result: { outcome: 'allowed-once' } });
  assert.equal((await first.next('done')).finishReason, 'completed');
  first.send({ type: 'stop' });
  await first.next('stopped');
  assert.equal((await first.exited).code, 0);
  const before = requests.length;
  const second = await runtime(t, { ...options, resume: true });
  assert.equal((await second.next('ready')).sessionId, 'session-1');
  const notice = await second.next('notice');
  assert.equal(notice.kind, 'workingDirectory');
  assert.equal(notice.text, 'DeepSeek resumed in `./nested folder`.\n\n');
  assert.equal(requests.length, before);
  second.send({ type: 'prompt', prompt: 'Continue' });
  assert.equal((await second.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  assert.equal(second.seen.filter(type => type === 'notice').length, 1);
  assert.ok(!JSON.stringify(requests.at(-1).input).includes(notice.text.trim()));
});

test('resumed folder notices hide external paths and tolerate unavailable metadata', async t => {
  for (const sessionId of ['cwd-outside', 'cwd-error', 'cwd-root', 'cwd-secret']) {
    const home = await mkdtemp(join(tmpdir(), 'zeron-deepseek-cwd-'));
    t.after(() => rm(home, { recursive: true, force: true }));
    await writeFile(join(home, sessionId + '.fixture'), '');
    if (sessionId === 'cwd-secret') await mkdir(join(home, 'workspace', 'synthetic-not-live'), { recursive: true });
    const peer = await runtime(t, { home, sessionId, resume: true });
    await peer.next('ready');
    peer.send({ type: 'prompt', prompt: 'continued' });
    assert.equal((await peer.next('done')).finalResponse, 'reply:continued');
    const notices = peer.frames.filter(f => f.type === 'notice');
    if (sessionId === 'cwd-outside') assert.match(notices[0].text, /outside the Zeron project/);
    else if (sessionId === 'cwd-secret') assert.match(notices[0].text, /project subfolder/);
    else assert.equal(notices.length, 0);
    assert.doesNotMatch(JSON.stringify(notices), /private|synthetic-not-live/);
  }
});

test('a failed /plan off stops a resumed start before any prompt', async t => {
  const home = await mkdtemp(join(tmpdir(), 'zeron-deepseek-resume-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  // A persisted session is what the resume looks for; the mode it was left in
  // is the runtime's, which is why a run that cannot leave it must not start.
  const first = await runtime(t, { home, sessionId: 'saved', plan: true });
  await first.next('ready');
  first.send({ type: 'prompt', prompt: 'draft a change' });
  await first.next('done');
  first.send({ type: 'stop' });
  await first.next('stopped');
  await first.exited;
  const second = await runtime(t, { home, sessionId: 'saved', resume: true, failPlanOff: true });
  const error = await second.next('error');
  assert.match(error.message, /Unable to leave DeepSeek plan mode/);
  assert.equal((await second.exited).code, 1);
  assert.ok(!second.frames.some(f => f.type === 'ready'), 'ready is never sent');
  assert.ok(!second.frames.some(f => f.type === 'notification' && f.params?.event?.type === 'turn/start'),
    'no prompt reaches the runtime');
});

test('plan mode enters through the same slash path as the permission preset, before the prompt', async t => {
  const peer = await runtime(t, { plan: true });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'draft a change' });
  assert.equal((await peer.next('done')).finishReason, 'completed');
  const command = id => String(id).startsWith('plan-') ? 'plan'
    : String(id).startsWith('permission-') ? 'permission' : String(id);
  const commands = peer.frames
    .filter(f => f.type === 'notification' && f.params?.event?.type === 'command/run')
    .map(f => command(f.params.event.data.commandId));
  assert.deepEqual(commands, ['permission', 'plan'], 'both modes are runtime commands, in that order');
  const promptAt = peer.frames.findIndex(f => f.type === 'notification' && f.params?.event?.type === 'turn/start');
  const planAt = peer.frames.findIndex(f => f.type === 'notification' && command(f.params?.event?.data?.commandId) === 'plan');
  assert.ok(planAt >= 0, 'the runtime saw a /plan command');
  assert.ok(promptAt >= 0 && planAt < promptAt, 'plan mode is entered before the user prompt reaches the model');
});

test('a failed /plan stops the start before any prompt reaches the runtime', async t => {
  const peer = await runtime(t, { plan: true, failPlan: true });
  const error = await peer.next('error');
  assert.match(error.message, /Unable to enter DeepSeek plan mode/);
  assert.equal((await peer.exited).code, 1);
  assert.ok(!peer.frames.some(f => f.type === 'ready'), 'ready is never sent');
  assert.ok(!peer.frames.some(f => f.type === 'notification' && f.params?.event?.type === 'turn/start'),
    'no prompt reaches the runtime');
});

test("a state-only command's text is a notice exactly once, before the turn ends", async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  for (const [prompt, reply] of [['/goal', 'Goal: no active goal.'],
    ['/compact', 'Condensed 4 history items; ~1234 tokens saved.']]) {
    const start = peer.seen.length;
    peer.send({ type: 'prompt', prompt });
    const notice = await peer.next('notice');
    const done = await peer.next('done');
    assert.equal(notice.text, reply);
    assert.equal(done.finishReason, 'completed');
    const tail = peer.seen.slice(start);
    assert.equal(tail.filter(type => type === 'notice').length, 1, `${prompt} noticed its text once`);
    assert.ok(tail.indexOf('notice') < tail.indexOf('done'), `${prompt} noticed before the turn ended`);
    assert.ok(!peer.frames.some(frame => frame.type === 'notice'), `${prompt} left no second notice`);
  }
});

test('published DSH goal commands persist, pause an active round on Stop, and never auto-resume', async t => {
  const home = await mkdtemp(join(tmpdir(), 'zeron-deepseek-goal-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  // Hold the model's first response open so a queued pause could never
  // succeed. Only explicit create and resume may send a request.
  let calls = 0;
  const server = createServer(request => { calls++; request.resume(); });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const baseURL = `http://127.0.0.1:${server.address().port}/anthropic`;
  async function open(resume) {
    const peer = await runtime(t, { realRuntime: true, home, baseURL, resume });
    await peer.next('ready');
    return peer;
  }
  async function inspect(peer, prompt, expected) {
    peer.send({ type: 'prompt', prompt });
    const notice = await peer.next('notice');
    const done = await peer.next('done');
    assert.equal(done.finishReason, 'completed');
    assert.equal(done.finalResponse, notice.text);
    assert.match(notice.text, expected);
  }
  async function interrupt(peer, prompt, pauseGoal) {
    const started = once(server, 'request', { signal: AbortSignal.timeout(10000) });
    peer.send({ type: 'prompt', prompt });
    await started;
    peer.send({ type: 'stop', pauseGoal });
    await peer.next('stopped');
    assert.equal((await peer.exited).code, 0);
    const changes = peer.frames.filter(f => f.method === 'session.event' && f.params.event.type === 'goal/change');
    assert.equal(changes.some(f => f.params.event.data.operation === 'pause'), pauseGoal);
  }

  const first = await open(false);
  await inspect(first, '/goal', /No goal is currently set/);
  assert.equal(calls, 0);
  await interrupt(first, '/goal inspect the project', true);
  const second = await open(true);
  await inspect(second, '/goal', /Status: paused[\s\S]*Objective: inspect the project[\s\S]*Activation: disarmed/);
  await inspect(second, '/goal edit check the tests', /Status: paused[\s\S]*Objective: check the tests/);
  assert.equal(calls, 1);
  // Ordinary teardown only disarms; it must not silently mutate a goal.
  await interrupt(second, '/goal resume', false);
  const third = await open(true);
  await inspect(third, '/goal', /Status: active[\s\S]*Objective: check the tests[\s\S]*Activation: disarmed/);
  await inspect(third, '/goal pause', /Status: paused/);
  await inspect(third, '/goal clear', /Goal cleared/);
  await inspect(third, '/goal', /No goal is currently set/);
  assert.equal(calls, 2);
});

test('a typed /goal whose reply is already visible gets no notice', async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: '/goal summarize the repo' });
  assert.equal((await peer.next('done')).finalResponse, 'Working on: summarize the repo');
  assert.equal(peer.seen.filter(type => type === 'notice').length, 0,
    'the assistant reply is the only visible text');
  const run = peer.frames.find(frame => frame.type === 'notification'
    && frame.params?.event?.type === 'command/run'
    && frame.params.event.data.name === 'goal');
  assert.equal(run?.params.event.data.args, ' summarize the repo');
});

test("a failing command's own text is a notice exactly once", async t => {
  const peer = await runtime(t);
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: '/goal edit' });
  const notice = await peer.next('notice');
  assert.equal(notice.text, 'Goal edit needs an objective.');
  assert.equal((await peer.next('done')).finishReason, 'error');
  assert.equal(peer.seen.filter(type => type === 'notice').length, 1);
});

// A list derived only as far as the English name would pass with the guard
// knowing nothing else; the catalog must contribute at least one locale token.
// `planTokens` seeds the base name itself, so the assertion counts one token
// more than `plan` rather than two locale spellings.
test('the plan guard cases carry a locale token beyond the base name', () => {
  assert.ok(planTokens.length >= 2,
    `the catalog read produced ${JSON.stringify(planTokens)}; with only the base name it contributed no locale token`);
});

for (const prompt of slashPrompts(planTokens, 'off')) {
  test(`a prompt cannot enter plan mode by starting with ${prompt}`, async t => {
    const peer = await runtime(t);
    await peer.next('ready');
    peer.send({ type: 'prompt', prompt });
    const error = await peer.next('error');
    assert.match(error.message, /Plan mode is set by Zeron when a run starts/);
    assert.equal((await peer.exited).code, 1);
    assert.ok(!peer.frames.some(f => f.type === 'notification' && f.params?.event?.type === 'turn/start'),
      `a ${prompt} prompt never becomes a command`);
  });
}

for (const prompt of slashPrompts(permissionTokens, 'x')) {
  test(`a prompt cannot change permissions by starting with ${prompt}`, async t => {
    const peer = await runtime(t);
    await peer.next('ready');
    peer.send({ type: 'prompt', prompt });
    const error = await peer.next('error');
    assert.match(error.message, /Change permissions through Zeron access controls/);
    assert.equal((await peer.exited).code, 1);
    assert.ok(!peer.frames.some(f => f.type === 'notification' && f.params?.event?.type === 'turn/start'),
      `a ${prompt} prompt never becomes a command`);
  });
}

for (const prompt of ['protocol-error', 'malformed-event']) {
  test(`actual SDK rejects ${prompt} without successful completion`, async t => {
    const peer = await runtime(t);
    await peer.next('ready');
    peer.send({ type: 'prompt', prompt });
    const error = await peer.next('error');
    assert.match(error.message, /SdkProtocolError/);
    assert.equal((await peer.exited).code, 1);
    assert.ok(!peer.frames.some(f => f.type === 'done'));
  });
}

test('native policy asks before unknown tools and cannot turn a refusal into permission', async () => {
  assert.equal(requiresApproval('supervised', 'bash'), true);
  assert.equal(requiresApproval('auto-accept-edits', 'write'), false);
  assert.equal(requiresApproval('auto-accept-edits', 'mcp__server__mutate'), true);
  assert.equal(requiresApproval('full-access', 'bash'), false);
  assert.throws(() => requiresApproval('invented', 'bash'));
  let gate;
  let guard;
  let modelGuard;
  let outcome = 'unavailable';
  let marker;
  const ctx = {
    on: (name, callback) => {
      if (name === 'llm/stream') modelGuard = callback;
      else { assert.equal(name, 'tools/pre-execute'); gate = callback; }
    },
    tools: { guard: callback => { guard = callback; } },
    approval: { request: async () => outcome },
    provide: (name, value) => { assert.equal(name, 'zeronPolicy'); marker = value; },
  };
  apply(ctx, { access: 'supervised' });
  assert.equal(marker.ready, true);
  const execution = () => ({ name: 'bash', callId: 'call', token: {}, agent: {}, signal: new AbortController().signal });
  const refused = execution();
  assert.equal((await gate(refused, async () => ({ kind: 'allow' }))).kind, 'deny');
  assert.match(guard(refused), /explicit approval/);
  outcome = 'allowed-once';
  const accepted = execution();
  assert.equal((await gate(accepted, async () => ({ kind: 'allow' }))).kind, 'allow');
  assert.equal(guard(accepted), undefined);
  assert.match(guard(execution()), /explicit approval/);
  let dispatched = false;
  // A route the host stamped is one DSH resolves; the official route keeps
  // its own two models, and a route id that is not one is refused.
  assert.doesNotThrow(() => modelGuard({ provider: 'openai', model: 'other' }, () => { dispatched = true; }));
  assert.equal(dispatched, true, "a host-stamped route's request is dispatched");
  dispatched = false;
  assert.throws(() => modelGuard({ provider: 'Not A Route', model: 'other' }, () => { dispatched = true; }), /only permits/);
  assert.equal(dispatched, false, "a refused route's request never is");
});

test('the official route runs its own models, and a host-stamped route its own', () => {
  for (const model of ['deepseek-flash', 'deepseek-v4-pro']) assert.doesNotThrow(() => assertRoute({ provider: 'deepseek-official', model }));
  // The official route offers nothing else.
  for (const model of ['deepseek-chat', 'another-model']) {
    assert.throws(() => assertRoute({ provider: 'deepseek-official', model }), /only permits official DeepSeek/);
  }
  // Any other route is one the host stamped (`ZERON_DEEPSEEK_PROVIDER`, which
  // never rides the wire); DSH resolves its models and reports an unknown one.
  for (const provider of ['openai', 'opencode-go', 'deepseek-account']) {
    assert.doesNotThrow(() => assertRoute({ provider, model: 'whatever' }));
  }
  for (const provider of ['Not A Route', '', 'UPPER', '-leading']) {
    assert.throws(() => assertRoute({ provider, model: 'x' }), /only permits official DeepSeek/);
  }
});

test('credential filtering retains only DeepSeek auth and explicit Git tools overlays', () => {
  const source = { PATH: '/bin', DEEPSEEK_API_KEY: 'synthetic-deepseek', OPENAI_API_KEY: 'forbidden',
    ANTHROPIC_API_KEY: 'forbidden', GH_TOKEN: 'synthetic-github', ZERON_RUN_FILE: 'synthetic-run-file', ZERON_ORIGIN: 'chat:test', ZERON_UNRELATED: 'forbidden', GIT_CONFIG_COUNT: '1',
    GIT_CONFIG_KEY_0: 'core.hooksPath', GIT_CONFIG_VALUE_0: '/trusted/hooks',
    GIT_CONFIG_KEY_9: 'forbidden', NODE_OPTIONS: '--require malicious.cjs' };
  const env = runtimeEnvironment(source);
  assert.equal(env.DEEPSEEK_API_KEY, source.DEEPSEEK_API_KEY);
  assert.equal(env.OPENAI_API_KEY, undefined);
  assert.equal(env.ANTHROPIC_API_KEY, undefined);
  assert.equal(env.NODE_OPTIONS, undefined);
  assert.equal(env.ZERON_RUN_FILE, source.ZERON_RUN_FILE);
  assert.equal(env.ZERON_ORIGIN, source.ZERON_ORIGIN);
  assert.equal(env.ZERON_UNRELATED, undefined);
  assert.equal(env.GIT_CONFIG_KEY_9, undefined);
  assert.deepEqual(trustedToolEnvironment(env), { GH_TOKEN: source.GH_TOKEN, ZERON_RUN_FILE: source.ZERON_RUN_FILE,
    ZERON_ORIGIN: source.ZERON_ORIGIN, GIT_CONFIG_COUNT: '1',
    GIT_CONFIG_KEY_0: 'core.hooksPath', GIT_CONFIG_VALUE_0: '/trusted/hooks' });
  assert.throws(() => runtimeEnvironment({ GIT_CONFIG_COUNT: '1' }), /Incomplete/);
});

// SUR-105: the Captain Drive tools only reach the Captain's own Drive (the
// plugin path-guards every call), so the policy treats them as the built-in
// read/edit pair — the read silently allowed, the write an edit.
test('a Captain Drive tool follows the access policy', () => {
  assert.equal(requiresApproval('supervised', 'captain_drive_read'), false);
  assert.equal(requiresApproval('supervised', 'captain_drive_write'), true);
  assert.equal(requiresApproval('auto-accept-edits', 'captain_drive_read'), false);
  assert.equal(requiresApproval('auto-accept-edits', 'captain_drive_write'), false);
  assert.equal(requiresApproval('full-access', 'captain_drive_read'), false);
  assert.equal(requiresApproval('full-access', 'captain_drive_write'), false);
  // Only the named pair joins the sets: an unlisted tool still asks.
  assert.equal(requiresApproval('supervised', 'captain_drive_delete'), true);
});

test('local Desktop adapter discovery and SDK turns share a route without exporting secrets', async t => {
  const home = await mkdtemp(join(tmpdir(), 'zeron-profile-test-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const profile = join(home, 'profiles', 'desktop');
  await mkdir(profile, { recursive: true });
  const requests = [];
  const server = createServer(async (req, res) => {
    let text = '';
    for await (const chunk of req) text += chunk;
    const input = JSON.parse(text);
    const { model } = input;
    requests.push({ auth: req.headers.authorization, ...input });
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    for (const [delta, finish_reason] of [[{ role: 'assistant', content: 'LOCAL_OK' }, null], [{}, 'stop']]) {
      const frame = { id: 'chatcmpl-demo', model, object: 'chat.completion.chunk', created: 1, choices: [{ index: 0, delta, finish_reason }] };
      res.write(`data: ${JSON.stringify(frame)}\n\n`);
    }
    res.end('data: [DONE]\n\n');
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => server.close());
  await writeFile(join(home, '.credentials.yaml'), 'version: 1\nrefs:\n  DSH_MODEL_API_KEY: synthetic-local\n', { mode: 0o600 });
  await writeFile(join(profile, 'cordis.patch.yml'), `- id: llm-pi-ai
  config:
    providers:
      dsh-model-codex:
        displayName: Codex
        api: openai-completions
        baseURL: http://127.0.0.1:${server.address().port}/v1
        apiKeyEnv: DSH_MODEL_API_KEY
        models:
          - id: demo
            input: [text, image]
            reasoningEfforts:
              low: low
              high: high
            compat:
              supportsReasoningEffort: true
          - id: deepseek-flash
            input: [text]
            reasoningEfforts: false
`);
  const options = { home, realRuntime: true, localProfile: true };
  const probe = await runtime(t, { ...options, catalogOnly: true });
  const { rows } = await probe.next('catalog');
  assert.equal((await probe.exited).code, 0);
  const vision = rows.find(r => r.provider === 'dsh-model-codex' && r.model === 'demo');
  assert.equal(vision?.imageInput, true);
  assert.deepEqual(vision?.reasoningEfforts, ['low', 'high']);
  const text = rows.find(r => r.provider === 'dsh-model-codex' && r.model === 'deepseek-flash');
  assert.equal(text?.imageInput, false);
  assert.deepEqual(text?.reasoningEfforts, []);
  assert.doesNotMatch(JSON.stringify(rows), /synthetic|DSH_MODEL_API_KEY|127\.0\.0\.1/);
  const png = join(home, 'workspace', 'vision.png');
  await writeFile(png, Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64'));
  const peer = await runtime(t, { ...options, provider: 'dsh-model-codex', model: 'demo', reasoningEffort: 'high' });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: 'Return the mock marker', attachments: [png] });
  assert.equal((await peer.next('done')).finalResponse, 'LOCAL_OK');
  peer.send({ type: 'stop' });
  await peer.next('stopped');
  await peer.exited;
  const stale = await runtime(t, { ...options, provider: 'dsh-model-codex', model: 'removed' });
  assert.match((await stale.next('error')).message, /unavailable|no configured model/);
  await stale.exited;
  const rejectsImage = await runtime(t, { ...options, provider: 'dsh-model-codex', model: 'deepseek-flash', sessionId: 'text-only' });
  await rejectsImage.next('ready');
  rejectsImage.send({ type: 'prompt', prompt: 'Cannot see this', attachments: [png] });
  assert.match((await rejectsImage.next('error')).message, /does not support image input/);
  await rejectsImage.exited;
  const rejectsEffort = await runtime(t, { ...options, provider: 'dsh-model-codex', model: 'demo', reasoningEffort: 'medium' });
  assert.match((await rejectsEffort.next('error')).message, /reasoning|effort/i);
  await rejectsEffort.exited;
  assert.equal(requests.length, 1);
  assert.equal(requests[0].auth, 'Bearer synthetic-local');
  assert.equal(requests[0].model, 'demo');
  assert.equal(requests[0].reasoning_effort, 'high');
  assert.ok(requests[0].messages.some(message => Array.isArray(message.content) &&
    message.content.some(part => part.type === 'image_url' && part.image_url.url.startsWith('data:image/png;base64,'))));

});

test('live DSH command discovery reports only natively routable trusted identities', async t => {
  const src = name => readFile(resolve(here, '../src/deepseek/', name), 'utf8');
  const [controlSource, childControlSource, slashSource] = await Promise.all(
    ['control.mjs', 'child_control.mjs', 'slash.mjs'].map(src));
  const { requests, baseURL } = await mockModel(t);
  const control = { controlSource, childControlSource, slashSource };
  const probe = await runtime(t, { realRuntime: true, baseURL,
    launch: { ...control, commandsOnly: true } });
  const { rows } = await probe.next('commands');
  assert.deepEqual(rows.map(row => row.name).sort(), ['compact', 'goal']);
  assert.ok(rows.every(row => row.description));
  assert.equal((await probe.exited).code, 0);
  const peer = await runtime(t, { realRuntime: true, baseURL, launch: control });
  await peer.next('ready');
  peer.send({ type: 'prompt', prompt: '/goal' });
  await peer.next('done');
  assert.equal(requests.length, 0, '/goal never becomes a model prompt');
  peer.send({ type: 'prompt', prompt: '/tmp' });
  assert.equal((await peer.next('done')).finalResponse, 'SDK_RUNTIME_OK');
  assert.equal(requests.length, 1, 'ordinary path prompts remain model input');
  peer.send({ type: 'prompt', prompt: '/export' });
  assert.match((await peer.next('error')).message, /unavailable/);
  assert.equal(requests.length, 1, 'unsupported commands do not become model prompts');
});

test('live slash catalog cannot advertise plugin shadows under builtin labels', async () => {
  const { listCommands } = await import('../src/deepseek/slash.mjs');
  const goal = { name: '目标', definitionId: '@deepseek-ai/dsh-command-goal', description: 'Goal' };
  const shadow = { name: 'goal', definitionId: 'other/plugin', description: 'Custom goal' };
  const ctx = { get: key => ({
    agents: { get: () => ({}) },
    commands: { list: () => [goal, shadow, { name: 'export', definitionId: '@deepseek-ai/dsh-session-log-export' }] },
  })[key] };
  assert.deepEqual(listCommands(ctx, 'test'), { rows: [], known: ['目标', 'goal', 'export'] });
});

test('direct child steering and stopping use the native agent without stopping the parent', async t => {
  let parentStarted = false;
  let childStarted;
  const firstChildModelCall = new Promise(resolve => { childStarted = resolve; });
  let goChild;
  const releaseFirst = new Promise(resolve => { goChild = resolve; });
  let observedSteer;
  const sawSteer = new Promise(resolve => { observedSteer = resolve; });
  let releaseLast;
  const waitUntilStop = new Promise(resolve => { releaseLast = resolve; });
  t.after(() => { goChild(); releaseLast(); });
  const { baseURL } = await mockModel(t, {plan: async input => {
    const payload = JSON.stringify(input.messages);
    if (payload.includes('DSH_CHILD_STEER_MARKER')) {
      observedSteer();
      await waitUntilStop;
      return;
    }
    if (payload.includes('DSH_CHILD_INITIAL_MARKER') && !payload.includes('DSH_ROOT_TASK_MARKER')) {
      childStarted();
      await releaseFirst;
      return { tool: 'list_agents', id: 'child-list', args: {} };
    }
    if (!parentStarted) {
      parentStarted = true;
      return { tool: 'subagent', id: 'spawn-one', args: {
        name:'checks', description:'Review the fixture', prompt:'DSH_CHILD_INITIAL_MARKER'
      } };
    }
  }});
  async function notify(peer, method) {
    for (;;) {
      const f = await peer.next('notification');
      if (f.method === method) return f.params;
    }
  }
  const peer = await runtime(t, { realRuntime: true, baseURL, nativeControl: true });
  assert.equal((await peer.next('ready')).childControl, true);
  peer.send({ type: 'prompt', prompt: 'DSH_ROOT_TASK_MARKER' });
  const spawn = await peer.next('request');
  peer.send({ type:'answer', id:spawn.id, result:{outcome:'allowed-once'} });
  const { childSessionId } = await notify(peer, 'subagent.started');
  await firstChildModelCall;
  peer.send({ type:'childControl', id:'foreign', childSessionId:'session-1', action:'interrupt' });
  assert.match((await peer.next('childControlResult')).error, /does not belong/);
  peer.send({ type:'childControl', id:'steer', childSessionId, action:'steer', text:'DSH_CHILD_STEER_MARKER' });
  const steer = await peer.next('childControlResult');
  assert.equal(steer.id, 'steer');
  assert.ok(steer.result?.messageId, JSON.stringify(steer));
  goChild();
  const timer = setTimeout(releaseLast, 4000);
  await Promise.race([sawSteer, new Promise((_,reject)=>setTimeout(()=>reject(new Error('native child did not see the steer')),3500))]);
  peer.send({ type:'childControl', id:'stop-child', childSessionId, action:'interrupt' });
  const stop = await peer.next('childControlResult');
  assert.equal(stop.result?.accepted, true, JSON.stringify(stop));
  const finished = await notify(peer, 'subagent.finished');
  clearTimeout(timer);
  releaseLast();
  assert.equal(finished.childSessionId, childSessionId);
  assert.equal(finished.stopReason, 'aborted');
  assert.equal((await peer.next('done')).finishReason, 'completed');
  peer.send({ type:'childControl', id:'stop-finished', childSessionId, action:'interrupt' });
  assert.match((await peer.next('childControlResult')).error, /no longer controllable|already finished/);
});

test('real DeepSeek Team mode config and read-only board survive resume; Off keeps saved tasks', async t => {
  const teamControlSource = await readFile(resolve(here, '../src/deepseek/team_control.mjs'), 'utf8');
  const { requests, baseURL } = await mockModel(t, {
    toolCalls: [{ name: 'team_task_create', input: { subject: 'Verify tests', description: 'Review the test results' } }],
  });
  async function launch(selected, home) {
    const peer = await runtime(t, { realRuntime: true, nativeControl: true, baseURL, home, resume: home !== undefined,
      launch: { teamControlSource, ...(selected === undefined ? {} : { agentTeams: selected }) } });
    await peer.next('ready');
    const { board } = await peer.next('teamBoard');
    return { peer, board };
  }
  async function stop(peer) {
    peer.send({ type: 'stop' });
    await peer.next('stopped');
    assert.equal((await peer.exited).code, 0);
  }
  const first = await launch(true);
  assert.equal(first.board.enabled, true);
  assert.deepEqual(first.board.tasks, []);
  first.peer.send({ type: 'prompt', prompt: 'Create a task for verifying tests' });
  const approval = await first.peer.next('request');
  assert.equal(approval.params.toolName, 'team_task_create');
  first.peer.send({ type: 'answer', id: approval.id, result: { outcome: 'allowed-once' } });
  const created = await first.peer.next('teamBoard');
  assert.equal(created.board.tasks[0].subject, 'Verify tests');
  await first.peer.next('done');
  assert.ok(requests[0].input.tools.some(t => t.name === 'team_task_create'));
  await stop(first.peer);
  const restored = await launch(undefined, first.peer.home);
  assert.equal(restored.board.enabled, true);
  assert.deepEqual(restored.board.tasks, created.board.tasks);
  await stop(restored.peer);
  const disabled = await launch(false, first.peer.home);
  assert.equal(disabled.board.enabled, false);
  assert.deepEqual(disabled.board.tasks, created.board.tasks);
  disabled.peer.send({ type: 'prompt', prompt: 'Return the mock marker' });
  await disabled.peer.next('done');
  assert.ok(!requests.at(-1).input.tools.some(t => t.name.startsWith('team_task_')));
  await stop(disabled.peer);
});
