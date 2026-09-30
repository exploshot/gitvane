import { privateToken, refreshPrivateToken, serverEnvironment } from './runtime.mjs';

const environment = serverEnvironment(privateToken());
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, environment);
globalThis[Symbol.for('gitvane.mcp.refreshToken')] = refreshPrivateToken;
const { startStdioServer } = await import('@hypothesi/tauri-mcp-server');
await startStdioServer({ name: 'gitvane-tauri-dev', version: '0.13.0' });
