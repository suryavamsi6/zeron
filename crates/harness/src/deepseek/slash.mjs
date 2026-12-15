// Match stable first-party identities. A plugin may occupy the same spelling;
// never advertise its handler as if it were a supported SDK builtin.
const identities = new Map([
  ['@deepseek-ai/dsh-command-goal', ['goal', '目标']],
  ['@deepseek-ai/dsh-command-compact', ['compact', '压缩']],
]);

export function listCommands(ctx, sessionId) {
  const agent = ctx.get('agents')?.get(sessionId);
  if (!agent) return { rows: [], known: [] };
  const all = ctx.get('commands')?.list(agent) ?? [];
  const rows = all.flatMap(row => {
    const [name, localized] = identities.get(row.definitionId) ?? [];
    if (!name || all.some(other => other.name === name && other !== row)) return [];
    return [{ name, description: String(row.description).slice(0, 512),
      spellings: [...new Set([name, localized, row.name])].filter(token =>
        !all.some(other => other.name === token && other !== row)),
      ...(row.input?.hint && { input_hint: String(row.input.hint).slice(0, 256) }) }];
  });
  const known = all.map(row => row.name).filter(name => /^[\p{L}][\p{L}\p{N}_-]{0,63}$/u.test(name));
  return { rows, known: [...new Set(known)].slice(0, 512) };
}
