import { privateTokenPath, refreshPrivateToken, serverEnvironment, tokenAtPath } from './runtime.mjs';

const tokenPath = privateTokenPath();
const environment = serverEnvironment(tokenAtPath(tokenPath));
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, environment);
globalThis[Symbol.for('gitvane.mcp.refreshToken')] = () => refreshPrivateToken(tokenPath);
const { startStdioServer } = await import('@hypothesi/tauri-mcp-server');
await startStdioServer({ name: 'gitvane-tauri-dev', version: '0.13.0' });
