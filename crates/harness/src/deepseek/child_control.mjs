import { randomUUID } from 'node:crypto';

// Consult the live DSH objects on each operation. A stored lane ref, an
// external catalog id, or a live agent in another tree cannot grant control.
export function createChildControl(ctx, rootId) {
  const discovered = new Set();
  ctx.on('session/created', session => {
    if (session.header.origin !== 'subagent' || session.id === rootId) return;
    const parent = session.header.parentSession;
    if (parent === rootId || discovered.has(parent)) discovered.add(session.id);
  });
  function supported() {
    const subagents = ctx.get('subagents');
    return typeof subagents?.rootOf === 'function' && typeof subagents?.prompt === 'function'
      && typeof subagents?.interruptByUser === 'function';
  }
  async function control({ childSessionId, action, text }, signal) {
    if (!supported()) throw new Error('This DeepSeek runtime does not support direct child controls');
    if (typeof childSessionId !== 'string' || !discovered.has(childSessionId))
      throw new Error('This worker does not belong to the active DeepSeek chat');
    const root = ctx.agents.get(rootId);
    const child = ctx.agents.get(childSessionId);
    const service = ctx.get('subagents');
    if (!root || !child || service.rootOf(child) !== root)
      throw new Error('This DeepSeek worker is no longer controllable');
    if (child.status !== 'running') throw new Error('This DeepSeek worker has already finished');
    if (action === 'interrupt') return service.interruptByUser(child.id);
    if (action !== 'steer' || typeof text !== 'string' || !text.trim() || text.length > 65536)
      throw new Error('Invalid DeepSeek child message');
    return service.prompt({
      childSessionId: child.id, requestId: randomUUID(), delivery: 'steer',
      content: [{ type: 'text', text }],
    }, signal);
  }
  return { supported, control };
}
