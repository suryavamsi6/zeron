// The SDK client treats dshBin as a Node script, not as a native executable.
// On Windows this script mirrors Desktop's registered dsh.cmd without involving
// cmd.exe (or letting a shell interpret the dynamic profile and patch paths).
import { spawn } from 'node:child_process';
import { access } from 'node:fs/promises';
import { isAbsolute, win32 } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export function desktopLaunch(localAppData) {
  if (!localAppData || !win32.isAbsolute(localAppData)) return null;
  const root = win32.join(localAppData, 'Programs', 'DeepSeek Harness');
  const cli = win32.join(root, 'resources', 'app.asar', 'dsh', 'node_modules', '@deepseek-ai', 'dsh-desktop-host', 'lib', 'cli.js');
  return {
    command: win32.join(root, 'DeepSeek Harness.exe'),
    argv: ['--expose-internals', cli],
    archive: win32.join(root, 'resources', 'app.asar'),
  };
}

export async function resolveCarrier() {
  if (process.platform !== 'win32') return {};
  const desktop = desktopLaunch(process.env.LOCALAPPDATA);
  if (!desktop) return {};
  try {
    // Node outside Electron cannot see individual files inside app.asar.
    await Promise.all([access(desktop.command), access(desktop.archive)]);
    return { dshBin: fileURLToPath(import.meta.url) };
  } catch {
    return {};
  }
}

if (process.argv[1] && isAbsolute(process.argv[1]) && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const desktop = desktopLaunch(process.env.LOCALAPPDATA);
  if (!desktop || process.platform !== 'win32') throw new Error('DeepSeek Desktop runtime is not installed');
  const child = spawn(desktop.command, [...desktop.argv, ...process.argv.slice(2)], {
    env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' },
    stdio: 'inherit',
    windowsHide: true,
  });
  child.once('error', () => {
    console.error('Could not launch the installed DeepSeek Desktop runtime.');
    process.exitCode = 1;
  });
  child.once('close', (code) => { process.exitCode = code ?? 1; });
  for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => child.kill(signal));
}
