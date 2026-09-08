import { spawn } from 'node:child_process';
import { privateToken, repositoryDirectory } from './runtime.mjs';

const child = spawn('pnpm', ['exec', 'tauri', 'dev', '--features', 'mcp-bridge', '--config', 'src-tauri/tauri.mcp.conf.json'], {
  cwd: repositoryDirectory,
  stdio: 'inherit',
  env: { ...process.env, GITVANE_MCP_ENABLED: '1', GITVANE_MCP_TOKEN: privateToken() },
});
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => child.kill(signal));
child.on('error', error => { console.error(error.message); process.exitCode = 1; });
child.on('exit', (code, signal) => { process.exitCode = code ?? (signal ? 1 : 0); });
