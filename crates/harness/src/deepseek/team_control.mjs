// Optional Host-only view of one live SDK Agent Team. No tool, transport,
// launcher patch or task mutation is registered by importing this file.
const MAX_BYTES = 1024 * 1024;

function board(sessionId, seq, value) {
  if (!Number.isSafeInteger(seq) || seq < -1 || typeof value?.enabled !== 'boolean'
      || !Array.isArray(value.tasks)) throw new Error('Invalid DeepSeek Agent Team projection');
  const state = { sessionId, asOfSeq: seq, enabled: value.enabled, tasks: [] };
  if (value.failure !== undefined) return { ...state, failure: 'projection_failed' };
  // Cordis validates the strict TeamProjection schema. Do not pass through
  // arbitrary fields, raw projection errors or an incomplete task graph.
  const tooLarge = () => ({ ...state, tasks: [], failure: 'board_too_large' });
  if (value.tasks.length > 256) return tooLarge();
  // Bound arrays of overlapping path warnings before JSON encoding, not
  // only after allocating one arbitrarily large string.
  let bytes = Buffer.byteLength(JSON.stringify(state));
  for (const task of value.tasks) {
    const { id, revision, subject, description, status, ownerId, ownerName,
      ready, blockedBy, writeScopes, writeScopeWarnings } = task;
    if (subject.length > 200 || description.length > 16384 || blockedBy.length > 256
        || writeScopes.length > 256 || writeScopeWarnings.length > 256) return tooLarge();
    let remaining = MAX_BYTES - bytes;
    for (const field of [id, subject, description, ownerId, ownerName, ...blockedBy,
      ...writeScopes, ...writeScopeWarnings]) {
      if (field === undefined) continue;
      remaining -= field.length;
      if (remaining < 0 || field.length > 16384) return tooLarge();
    }
    const item = { id, revision, subject, description, status, ownerId, ownerName,
      ready, blockedBy: [...blockedBy], writeScopes: [...writeScopes],
      writeScopeWarnings: [...writeScopeWarnings] };
    bytes += Buffer.byteLength(JSON.stringify(item)) + 1;
    if (bytes > MAX_BYTES) return tooLarge();
    state.tasks.push(item);
  }
  return state;
}

export function createTeamControl(ctx, rootId, { enabled = false } = {}) {
  let saving = false;
  function supported() {
    if (enabled !== true || typeof rootId !== 'string' || !rootId) return false;
    const projections = ctx.get('sessionProjections');
    return typeof ctx.get('agentTeams')?.setEnabled === 'function'
      && typeof ctx.get('subagents')?.rootOf === 'function'
      && typeof projections?.snapshot === 'function'
      && typeof projections?.onChanged === 'function';
  }
  function liveRoot() {
    if (!supported()) throw new Error('Agent Teams is unavailable');
    const root = ctx.agents.get(rootId);
    if (!root || root.session.id !== rootId || root.session.header.origin === 'subagent'
        || ctx.get('subagents').rootOf(root) !== root) {
      throw new Error('Agent Teams requires the live root chat');
    }
    return root;
  }
  function snapshot() {
    const root = liveRoot();
    const { asOfSeq, values } = ctx.get('sessionProjections').snapshot(root.session, ['agentTeam']);
    return board(rootId, asOfSeq, values.agentTeam);
  }
  async function setEnabled(selected, signal) {
    if (typeof selected !== 'boolean') throw new Error('Invalid Agent Teams selection');
    if (saving) throw new Error('An Agent Teams selection is already pending');
    signal?.throwIfAborted();
    const root = liveRoot();
    if (selected && snapshot().failure) throw new Error('Cannot enable an unavailable Agent Teams board');
    saving = true;
    try {
      // A failed flush can leave a live but unsaved selection; the caller
      // should refresh the snapshot and let the user retry the same value.
      await ctx.get('agentTeams').setEnabled(root, selected, signal);
    } catch {
      throw new Error('Could not confirm the saved Agent Teams selection; refresh and retry');
    } finally {
      saving = false;
    }
    if (liveRoot() !== root) throw new Error('DeepSeek chat changed while saving Agent Teams');
    return snapshot();
  }
  function subscribe(publish) {
    const root = liveRoot();
    let seq = -2;
    const dispose = ctx.get('sessionProjections').onChanged((session, key, value, nextSeq) => {
      if (session !== root.session || key !== 'agentTeam' || nextSeq <= seq) return;
      try {
        if (liveRoot() !== root) return;
        seq = nextSeq;
        publish(board(rootId, nextSeq, value));
      } catch {
        // A detached Host or closed writer must never abort an SDK commit.
        dispose();
      }
    });
    try {
      const initial = snapshot();
      seq = initial.asOfSeq;
      publish(initial);
    } catch (error) {
      dispose();
      throw error;
    }
    return dispose;
  }
  return { supported, snapshot, setEnabled, subscribe };
}
