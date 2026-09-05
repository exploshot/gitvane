import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, readdirSync, chmodSync, statSync, symlinkSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import { tokenAtPath, serverEnvironment, repositoryDirectory, toolDirectory } from '../runtime.mjs';

test('token is private, stable, and rejects malformed or exposed files and symlinks', () => {
  const directory = mkdtempSync(join(tmpdir(), 'gitvane-mcp-auth-'));
  try {
    const path = join(directory, 'token');
    const token = tokenAtPath(path);
    assert.match(token, /^[0-9a-f]{64}$/);
    assert.equal(tokenAtPath(path), token);
    assert.equal(statSync(path).mode & 0o777, 0o600);
    chmodSync(path, 0o644);
    assert.throws(() => tokenAtPath(path), /0600/);
    chmodSync(path, 0o600);
    writeFileSync(path, 'invalid');
    assert.throws(() => tokenAtPath(path), /Invalid MCP token/);
    const link = join(directory, 'link');
    symlinkSync(path, link);
    assert.throws(() => tokenAtPath(link));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('server environment removes inherited credentials and remote endpoint overrides', () => {
  process.env.GITVANE_TEST_SECRET = 'fixture-secret';
  process.env.MCP_BRIDGE_HOST = 'remote.invalid';
  try {
    const env = serverEnvironment('a'.repeat(64));
    assert.equal(env.GITVANE_TEST_SECRET, undefined);
    assert.equal(env.MCP_BRIDGE_HOST, '127.0.0.1');
    assert.equal(env.MCP_BRIDGE_PORT, '19323');
    assert.equal(env.MCP_BRIDGE_CWD, repositoryDirectory);
  } finally {
    delete process.env.GITVANE_TEST_SECRET;
    delete process.env.MCP_BRIDGE_HOST;
  }
});

test('installed locked dependency closure has no executable install hooks', () => {
  const manifest = JSON.parse(readFileSync(join(toolDirectory, 'package.json'), 'utf8'));
  assert.equal(manifest.dependencies['@hypothesi/tauri-mcp-server'], '0.13.0');
  const store = join(toolDirectory, 'node_modules/.pnpm');
  const manifests = [];
  for (const entry of readdirSync(store, { withFileTypes: true })) {
    if (!entry.isDirectory() || entry.name === 'node_modules') continue;
    const modules = join(store, entry.name, 'node_modules');
    for (const packageEntry of readdirSync(modules, { withFileTypes: true })) {
      if (!packageEntry.isDirectory()) continue;
      const directories = packageEntry.name.startsWith('@')
        ? readdirSync(join(modules, packageEntry.name), { withFileTypes: true }).filter(item => item.isDirectory()).map(item => join(modules, packageEntry.name, item.name))
        : [join(modules, packageEntry.name)];
      for (const directory of directories) manifests.push(JSON.parse(readFileSync(join(directory, 'package.json'), 'utf8')));
    }
  }
  assert.ok(manifests.length >= Object.keys(manifest.dependencies).length + 7);
  const offenders = manifests.filter(item => ['preinstall', 'install', 'postinstall'].some(hook => item.scripts?.[hook]));
  assert.deepEqual(offenders.map(item => item.name), []);
  console.log(`Audited ${manifests.length} installed dependency manifests; install hooks: ${offenders.length}`);
});

test('stdio initializes and exposes nonempty Tauri tools without contacting an app', { timeout: 15000 }, async () => {
  const fixtureGit = mkdtempSync(join(tmpdir(), 'gitvane-mcp-git-'));
  execFileSync('git', ['init', '--bare', fixtureGit], { stdio: 'ignore' });
  const child = spawn(process.execPath, [resolve(toolDirectory, 'server.mjs')], {
    cwd: repositoryDirectory,
    env: { ...process.env, GIT_DIR: fixtureGit },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let buffer = '';
  const responses = new Map();
  child.stdout.setEncoding('utf8');
  child.stdout.on('data', chunk => {
    buffer += chunk;
    while (buffer.includes('\n')) {
      const position = buffer.indexOf('\n');
      const line = buffer.slice(0, position);
      buffer = buffer.slice(position + 1);
      const message = JSON.parse(line);
      responses.get(message.id)?.(message);
    }
  });
  const request = (id, method, params) => new Promise((resolveRequest, reject) => {
    const timer = setTimeout(() => reject(new Error(`MCP ${method} timed out`)), 8000);
    responses.set(id, message => { clearTimeout(timer); resolveRequest(message); });
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
  });
  try {
    const init = await request(1, 'initialize', { protocolVersion: '2024-11-05', capabilities: {}, clientInfo: { name: 'gitvane-fixture', version: '1' } });
    assert.equal(init.result.serverInfo.version, '0.13.0');
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n');
    const response = await request(2, 'tools/list', {});
    assert.ok(response.result.tools.length >= 15);
    for (const name of ['driver_session', 'webview_screenshot', 'webview_interact', 'webview_dom_snapshot']) {
      assert.ok(response.result.tools.some(tool => tool.name === name), name);
    }
  } finally {
    child.kill('SIGTERM');
    await new Promise(resolveExit => child.once('exit', resolveExit));
    rmSync(fixtureGit, { recursive: true, force: true });
  }
});
