// Cordis extension of the stock SDK server. Only the inherited host stdio pipe
// can call these methods: no socket, model tool, or chat command is exposed.
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
import { PassThrough } from 'node:stream';
import { pathToFileURL } from 'node:url';
import { createChildControl } from './child_control.mjs';

export const name = 'zeron-sdk-control';
export const inject = ['agents', 'workingDirectory', 'sdkAppStartup', 'loader', 'zeronPolicy', 'subagents', 'commands'];
const METHODS = new Set(['zeron/capabilities', 'zeron/childControl', 'zeron/commands', 'zeron/teamSnapshot', 'zeron/teamSetEnabled']);

export async function apply(ctx, config) {
  // Resolve against the process's own dsh launcher, not the shim's npm
  // prefix: installed Desktop runs its SDK and Cordis within app.asar.
  const require = createRequire(pathToFileURL(process.argv[1]));
  const url = pathToFileURL(require.resolve('@deepseek-ai/dsh-sdk-jsonrpc-server')).href;
  const stock = await import(url);
  const slash = config.slash ? await import(config.slash) : null;
  const root = config.root;
  const teams = config.team ? (await import(config.team)).createTeamControl(ctx, root, {enabled: true}) : null;
  const children = createChildControl(ctx, root);
  const input = new PassThrough();
  stock.apply(ctx, { input, maxTokensAsSuccess: false, startupWaitMs: 5000 });
  ctx.effect(() => {
    const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
    const abort = new AbortController();
    let active = 0;
    async function call(method, params) {
      if (method === 'zeron/capabilities') return { childControl: children.supported(), teamControl: teams?.supported() === true };
      if (params?.sessionId !== root) throw new Error('Wrong DeepSeek chat');
      if (method === 'zeron/teamSnapshot' || method === 'zeron/teamSetEnabled') {
        if (!teams?.supported()) throw new Error('Agent Teams is unavailable');
        return method === 'zeron/teamSetEnabled'
          ? teams.setEnabled(params.enabled, abort.signal)
          : teams.snapshot();
      }
      if (method === 'zeron/childControl') return children.control(params, abort.signal);
      return slash ? slash.listCommands(ctx, root) : [];
    }
    lines.on('line', line => {
      let frame;
      try { frame = JSON.parse(line); } catch { /* the stock transport reports parse failures */ }
      if (frame?.jsonrpc !== '2.0' || !METHODS.has(frame.method) ||
          !['number', 'string'].includes(typeof frame.id)) {
        if (!input.write(line + '\n')) {
          lines.pause();
          input.once('drain', () => lines.resume());
        }
        return;
      }
      if (active >= 8) {
        process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: frame.id,
          error: { code: -32000, message: 'Too many pending DeepSeek host requests' } }) + '\n');
        return;
      }
      active++;
      void call(frame.method, frame.params).then(
        result => ({ result }),
        error => ({ error: { code: -32000, message: String(error?.message ?? 'DeepSeek request failed').slice(0, 512) } }),
      ).then(payload => {
        if (!abort.signal.aborted)
          process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: frame.id, ...payload }) + '\n');
      }).finally(() => { active--; });
    });
    lines.on('close', () => input.end());
    return () => {
      abort.abort();
      lines.close();
      input.end();
    };
  }, 'zeron.sdk.control');
}
