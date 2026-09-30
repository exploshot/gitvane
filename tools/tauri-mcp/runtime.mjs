import { constants, closeSync, fstatSync, openSync, readFileSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const toolDirectory = dirname(fileURLToPath(import.meta.url));
export const repositoryDirectory = resolve(toolDirectory, '../..');
export const bridgePort = '19323';
const tokenBytes = 32;
const tokenPattern = /^[0-9a-f]{64}$/;
const privateFileMode = 0o600;
const environmentAllowlist = new Set(['PATH', 'HOME', 'USER', 'LOGNAME', 'TMPDIR', 'LANG', 'LC_ALL', 'TERM']);

export function privateToken() {
  return tokenAtPath(privateTokenPath());
}

export function refreshPrivateToken() {
  const token = privateToken();
  process.env.GITVANE_MCP_TOKEN = token;
  return token;
}

function privateTokenPath() {
  return execFileSync('git', ['rev-parse', '--path-format=absolute', '--git-path', 'gitvane-mcp.token'], {
    cwd: repositoryDirectory,
    encoding: 'utf8',
  }).trim();
}

export function rotatePrivateToken() {
  return rotateTokenAtPath(privateTokenPath());
}

export function rotateTokenAtPath(tokenPath) {
  tokenAtPath(tokenPath);
  const temporaryPath = `${tokenPath}.${process.pid}.${randomBytes(8).toString('hex')}`;
  let descriptor;
  try {
    descriptor = openSync(temporaryPath, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, privateFileMode);
    writeFileSync(descriptor, randomBytes(tokenBytes).toString('hex'));
    closeSync(descriptor);
    descriptor = undefined;
    renameSync(temporaryPath, tokenPath);
  } catch (error) {
    if (descriptor !== undefined) closeSync(descriptor);
    try { unlinkSync(temporaryPath); } catch (cleanupError) { if (cleanupError.code !== 'ENOENT') throw cleanupError; }
    throw error;
  }
  return tokenAtPath(tokenPath);
}

export function tokenAtPath(tokenPath) {
  let descriptor;
  try {
    descriptor = openSync(tokenPath, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, privateFileMode);
    writeFileSync(descriptor, randomBytes(tokenBytes).toString('hex'));
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
  }
  descriptor = openSync(tokenPath, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const stat = fstatSync(descriptor);
    if (!stat.isFile() || stat.uid !== process.getuid() || (stat.mode & 0o777) !== privateFileMode) {
      throw new Error('MCP token must be an owned regular file with mode 0600.');
    }
    const token = readFileSync(descriptor, 'utf8');
    if (!tokenPattern.test(token)) throw new Error('Invalid MCP token file; refusing to start.');
    return token;
  } finally {
    closeSync(descriptor);
  }
}

export function serverEnvironment(token) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => environmentAllowlist.has(key)));
  return {
    ...env,
    GITVANE_MCP_TOKEN: token,
    MCP_BRIDGE_HOST: '127.0.0.1',
    MCP_BRIDGE_PORT: bridgePort,
    MCP_BRIDGE_CWD: repositoryDirectory,
  };
}
