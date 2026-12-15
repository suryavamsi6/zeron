import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createRequire } from 'node:module';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createTeamControl } from '../src/deepseek/team_control.mjs';

test('Agent Teams is off by default and never targets another root or descendant', async () => {
  const off = createTeamControl({}, 'a');
  assert.equal(off.supported(), false);
  assert.throws(off.snapshot, /unavailable/);
  const root = { session: { id: 'a', header: {} } };
  const ctx = {
    get(key) { return this[key]; },
    agents: { get: () => root },
    agentTeams: { setEnabled: assert.fail },
    sessionProjections: { snapshot: assert.fail, onChanged: assert.fail },
    subagents: { rootOf: () => ({}) },
  };
  const controls = createTeamControl(ctx, 'a', { enabled: true });
  assert.throws(controls.snapshot, /live root/);
  await assert.rejects(controls.setEnabled(true), /live root/);
  await assert.rejects(controls.setEnabled('true'), /Invalid/);
  ctx.subagents.rootOf = () => root;
  root.session.header.origin = 'subagent';
  assert.throws(controls.snapshot, /live root/);
  assert.throws(createTeamControl(ctx, 'b', { enabled: true }).snapshot, /live root/);
});

test('real pinned SDK: Agent Teams defaults off, streams dependencies and ownership, restores then disables without data loss', async t => {
  const sdkRoot = process.env.ZERON_DEEPSEEK_SDK_DIR;
  assert.ok(sdkRoot, 'Set ZERON_DEEPSEEK_SDK_DIR to the installed pinned npm prefix');
  const require = createRequire(join(sdkRoot, 'package.json'));
  const { DeepSeekHarness } = await import(pathToFileURL(require.resolve('@deepseek-ai/dsh-sdk-client')).href);
  const home = await mkdtemp(join(tmpdir(), 'zeron-team-test-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const rootId = 'team-session';
  async function run(resume) {
    const result = join(home, resume ? 'resume.json' : 'create.json');
    const patch = join(home, 'team.patch.yml');
    const rows = [
      ...['schedule', 'tool-schedule', 'tool-plugin-manager'].map(id => ({ id, disabled: true })),
      { insert: [{ id: 'test-team', name: new URL('./fixtures/deepseek-team.mjs', import.meta.url).href,
        config: { result, rootId, resume } }] },
    ];
    await writeFile(patch, rows.map(row => '- ' + JSON.stringify(row)).join('\n') + '\n');
    const harness = new DeepSeekHarness({
      profile: 'sdk', dshHome: home, cwd: home, processCwd: home, patches: [patch],
      model: 'deepseek-flash', provider: 'deepseek-official',
      env: { HOME: home, PATH: process.env.PATH, SystemRoot: process.env.SystemRoot,
        DEEPSEEK_API_KEY: 'dummy', DEEPSEEK_BASE_URL: 'http://127.0.0.1:9/anthropic' },
    });
    try {
      await harness.start();
      const session = resume ? await harness.resumeSession(rootId) : harness.session(rootId);
      await session.getWorkingDirectory();
      return JSON.parse(await readFile(result, 'utf8'));
    } finally {
      await harness.close();
    }
  }
  const first = await run(false);
  assert.deepEqual(first.before, []);
  assert.deepEqual(first.after, ['team_task_create', 'team_task_get', 'team_task_list', 'team_task_update']);
  assert.equal(first.frames[0].enabled, false);
  assert.equal(first.frames[1].enabled, true);
  assert.deepEqual(first.frames.map(f => f.tasks.length), [0, 0, 1, 2, 2]);
  const [review, verify] = first.snapshot.tasks;
  assert.equal(review.status, 'in_progress');
  assert.equal(review.ownerId, rootId);
  assert.equal(review.revision, 2);
  assert.deepEqual(verify.blockedBy, [review.id]);
  assert.equal(verify.ready, false);
  assert.deepEqual(first.frames.at(-1).tasks, first.snapshot.tasks);
  const next = await run(true);
  assert.deepEqual(next.before, first.after);
  assert.deepEqual(next.after, []);
  assert.equal(next.frames[0].enabled, true);
  assert.deepEqual(next.frames[0].tasks, first.snapshot.tasks);
  assert.equal(next.snapshot.enabled, false);
  assert.deepEqual(next.snapshot.tasks, first.snapshot.tasks);
});

test('team feed isolates roots and stale frames; malformed and oversized boards do not leak', async () => {
  const root = { session: { id: 'root', header: {} } };
  const value = { enabled: false, tasks: [] };
  let emit;
  const controls = createTeamControl({
    get(key) { return this[key]; },
    agents: { get: () => root },
    subagents: { rootOf: () => root },
    agentTeams: { setEnabled: async () => { throw new Error('private path'); } },
    sessionProjections: {
      snapshot: () => ({ asOfSeq: 3, values: { agentTeam: value } }),
      onChanged(callback) { emit = callback; return () => { emit = undefined; }; },
    },
  }, 'root', { enabled: true });
  const frames = [];
  const dispose = controls.subscribe(frame => frames.push(frame));
  emit({ ...root.session }, 'agentTeam', value, 4);
  emit(root.session, 'other', value, 4);
  emit(root.session, 'agentTeam', value, 2);
  emit(root.session, 'agentTeam', { ...value, failure: 'private path' }, 4);
  emit(root.session, 'agentTeam', { ...value, tasks: Array(257).fill({}) }, 5);
  assert.deepEqual(frames.map(frame => frame.asOfSeq), [3, 4, 5]);
  assert.equal(frames[1].failure, 'projection_failed');
  assert.equal(frames[2].failure, 'board_too_large');
  assert.ok(!JSON.stringify(frames).includes('private path'));
  await assert.rejects(controls.setEnabled(true), { message: 'Could not confirm the saved Agent Teams selection; refresh and retry' });
  const abort = new AbortController();
  abort.abort();
  await assert.rejects(controls.setEnabled(true, abort.signal), { name: 'AbortError' });
  dispose();
  assert.equal(emit, undefined);
});
