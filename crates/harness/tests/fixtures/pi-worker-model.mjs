// Loopback-only OpenAI-compatible endpoint for real Pi parent + child RPC processes.
// A barrier makes the capacity check and the targeted stop independent of launch speed.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { writeFileSync } from 'node:fs';

let sequence = 0;
let alpha, beta, bothStarted, reviewer, expectedReaders;
const ready = new Promise(resolve => { bothStarted = resolve; });
const reply = (res, content) => {
  const tool = typeof content !== 'string';
  const delta = tool ? { tool_calls: [{ index: 0, id: 'call_' + ++sequence, type: 'function',
    function: { name: content[0], arguments: JSON.stringify(content[1]) } }] } : { content };
  const chunk = (delta, finish_reason) => 'data: ' + JSON.stringify({
    id: 'chatcmpl-local', object: 'chat.completion.chunk', created: 100, model: 'mock',
    choices: [{ index: 0, delta, finish_reason }],
  }) + '\n\n';
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  res.end(chunk({role: 'assistant', ...delta}, null) + chunk({}, tool ? 'tool_calls' : 'stop') + 'data: [DONE]\n\n');
};
const server = createServer(async (req, res) => {
  let data = '';
  for await (const chunk of req) data += chunk;
  const { messages, tools, model } = JSON.parse(data);
  const names = tools.map(t => t.function.name).sort();
  const user = messages.findLast(m => m.role === 'user');
  const prompt = JSON.stringify(user.content);
  // Check the actual provider request, including live steering and saved-session resume.
  assert.equal(model, /beta-assignment|steer-beta|continue-beta/.test(prompt) ? 'mock-review' : 'mock');
  const results = messages.slice(messages.lastIndexOf(user) + 1).filter(m => m.role === 'tool');
  const id = index => JSON.parse(results[index].content).id;
  const spawn = (role,task) => reply(res, ['pi_spawn_agent', {role,task,background:true}]);
  if (prompt.includes('worker returned')) return reply(res, 'combined');
  if (prompt.includes('probe-background')) {
    if (!results.length) return spawn('Planner','independent');
    return reply(res,'parent first');
  }
  if (prompt.includes('independent')) return reply(res,'worker returned');
  if (prompt.includes('probe-off')) {
    assert.ok(!names.includes('pi_spawn_agent'));
    return reply(res, 'not available');
  }
  if (prompt.includes('probe-manual')) {
    assert.ok(names.includes('pi_spawn_agent'));
    return results.length ? reply(res, 'declined') : spawn('Planner', 'should not run');
  }
  if (prompt.includes('probe-resume')) {
    if (!results.length) return reply(res, ['pi_send_input', {id:reviewer, text:'continue-beta'}]);
    if (results.length === 1) return reply(res, ['pi_wait_agent', {id:reviewer}]);
    assert.match(results[1].content, /beta resumed/);
    return reply(res, 'parent resumed');
  }
  if (prompt.includes('probe-auto')) {
    assert.ok(names.includes('pi_spawn_agent'));
    assert.ok(names.includes('read'));
    expectedReaders = ['find','grep','ls','read']
      .filter(tool => names.includes('bash') || names.includes(tool))
      .map(tool => 'worker_' + tool);
    assert.ok(!JSON.stringify(messages).includes('child-only-file-content'));
    switch (results.length) {
      case 0: return spawn('Explorer','alpha-assignment');
      case 1: return spawn('Reviewer','beta-assignment');
      case 2:
        assert.notEqual(id(0), id(1));
        await ready;
        return spawn('Planner','excess-assignment');
      case 3:
        assert.match(results[2].content, /already active/i);
        reviewer = id(1);
        return reply(res, ['pi_wait_agent', {id:id(0)}]);
      case 4:
        reply(beta,'beta checkpoint');
        return reply(res, ['pi_wait_agent', {id:id(1)}]);
      default:
        assert.match(results[4].content, /beta completed/);
        return reply(res, 'parent completed');
    }
  }
  assert.deepEqual(names, expectedReaders);
  assert.ok(names.includes('worker_read'));
  if (prompt.includes('steer-beta')) {
    assert.ok(JSON.stringify(messages).includes('beta checkpoint'));
    return reply(res, 'beta completed');
  }
  if (prompt.includes('continue-beta')) {
    assert.ok(JSON.stringify(messages).includes('child-only-file-content'));
    return reply(res, 'beta resumed');
  }
  if (prompt.includes('alpha-assignment')) {
    alpha = res; // Remains blocked until aborted by the parent.
  } else if (prompt.includes('beta-assignment')) {
    if (!results.length) return reply(res, ['worker_read', {path:'fixture.txt'}]);
    assert.match(results[0].content, /child-only-file-content/);
    beta = res;
  } else {
    assert.fail('unexpected worker: ' + prompt);
  }
  if (alpha && beta) bothStarted();
});
server.listen(0,'127.0.0.1',() => {
  writeFileSync('agent/models.json', JSON.stringify({providers:{'worker-probe':{
    baseUrl:'http://127.0.0.1:' + server.address().port + '/v1',
    api:'openai-completions', apiKey:'local', models:[{id:'mock'},{id:'mock-review'}],
  }}}));
  writeFileSync('agent/zeron-pi-workers.json', JSON.stringify({
    roles: {Reviewer: {provider: 'worker-probe', model: 'mock-review'}},
  }));
  console.log('ready');
});
