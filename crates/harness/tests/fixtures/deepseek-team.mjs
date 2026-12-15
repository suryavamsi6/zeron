// Loaded only by the isolated SDK integration test, with no model requests.
import { writeFile } from 'node:fs/promises';
import { createTeamControl } from '../../src/deepseek/team_control.mjs';
export const name = 'zeron-team-test';
export const inject = ['agents', 'subagents', 'agentTeams', 'sessionProjections', 'tools'];

export function apply(ctx, { result, rootId, resume }) {
  ctx.on('agent/created', async ({ agent }) => {
    if (agent.id !== rootId) return;
    const controls = createTeamControl(ctx, rootId, { enabled: true });
    async function availableTools() {
      const tools = await ctx.tools.resolve({
        agent, modelSelection: agent.model.current(), signal: new AbortController().signal,
      });
      try {
        return ctx.tools.definitions(agent, tools).map(tool => tool.name)
          .filter(name => /^(team_task_|schedule_|plugin_manager)/.test(name)).sort();
      } finally {
        tools.dispose();
      }
    }
    const before = await availableTools();
    const frames = [];
    const dispose = controls.subscribe(frame => frames.push(frame));
    try {
      if (resume) {
        await controls.setEnabled(false);
      } else {
        await controls.setEnabled(true);
        const first = await ctx.agentTeams.createTask(agent, {
          subject: 'Review', description: 'Review changes', writeScopes: ['src'],
        });
        await ctx.agentTeams.createTask(agent, {
          subject: 'Verify', description: 'Verify changes', blockedBy: [first.id],
        });
        await ctx.agentTeams.updateTask(agent, {
          taskId: first.id, expectedRevision: first.revision, action: 'claim',
        });
      }
      await writeFile(result, JSON.stringify({ before, after: await availableTools(), frames, snapshot: controls.snapshot() }));
    } finally {
      dispose();
    }
  });
}
