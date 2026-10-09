import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, readdirSync, chmodSync, statSync, symlinkSync, writeFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import {
  rotateTokenAtPath,
  serverEnvironment,
  tokenAtPath,
  repositoryDirectory,
  toolDirectory,
} from '../runtime.mjs';
import { findPortHolder, isStaleOrphanOfThisTool, portIsFree } from '../port-guard.mjs';
import { runRestartLoop } from '../restart-loop.mjs';
import { findTauriAncestor } from '../vite-dev.mjs';
import { runViteDev } from '../vite-dev.mjs';

const supervisorFixture = resolve(toolDirectory, 'tests/supervised-port-fixture.mjs');
const portHolderFixture = resolve(toolDirectory, 'tests/port-holder-fixture.mjs');
const loopbackHost = '127.0.0.1';
const teardownTimeoutMs = 5000;
const recheckMs = 25;
const bridgePort = 19323;

test('vite launcher refuses to spawn when generated bindings are stale', async () => {
  let checked = false;
  await assert.rejects(runViteDev({
    checkBindings: () => {
      checked = true;
      throw new Error('Run make generate-types');
    },
    command: 'this-command-must-not-run',
  }), /make generate-types/);
  assert.equal(checked, true);
});

test('development launch restarts after a child exits until shutdown is requested', async () => {
  const exits = [{ code: 101, signal: null }, { code: 0, signal: null }];
  let starts = 0;
  let stopping = false;
  const result = await runRestartLoop(async () => {
    starts += 1;
    const exit = exits.shift();
    if (starts === 2) stopping = true;
    return exit;
  }, () => stopping, 0);
  assert.equal(starts, 2, 'fixture must exercise multiple child launches');
  assert.equal(result.code, 0);
  assert.equal(exits.length, 0);
});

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

test('new development launch rotates the token while retaining private file mode', () => {
  const directory = mkdtempSync(join(tmpdir(), 'gitvane-mcp-rotation-'));
  try {
    const path = join(directory, 'token');
    const oldToken = tokenAtPath(path);
    const newToken = rotateTokenAtPath(path);
    assert.notEqual(newToken, oldToken);
    assert.equal(tokenAtPath(path), newToken);
    assert.equal(statSync(path).mode & 0o777, 0o600);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('driver session authenticates with a rotated token without restarting stdio server', { timeout: 15000 }, async () => {
  const fixtureGit = mkdtempSync(join(tmpdir(), 'gitvane-mcp-session-'));
  execFileSync('git', ['init', '--bare', fixtureGit], { stdio: 'ignore' });
  const tokenPath = join(fixtureGit, 'gitvane-mcp.token');
  const staleToken = tokenAtPath(tokenPath);
  const authorization = [];
  const bridge = createServer();
  const bridgeSockets = new Set();
  bridge.on('upgrade', (request, socket) => {
    bridgeSockets.add(socket);
    socket.on('close', () => bridgeSockets.delete(socket));
    const token = request.headers.authorization?.replace(/^Bearer /, '');
    authorization.push(token);
    if (token !== tokenAtPath(tokenPath)) {
      socket.end('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n');
      return;
    }
    const accept = createHash('sha1')
      .update(`${request.headers['sec-websocket-key']}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest('base64');
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
  });
  const child = spawn(process.execPath, [resolve(toolDirectory, 'server.mjs')], {
    cwd: repositoryDirectory,
    env: { ...process.env, GIT_DIR: fixtureGit },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const childExited = new Promise(resolveExit => child.once('exit', resolveExit));
  let stdout = '';
  let stderr = '';
  let buffer = '';
  const responses = new Map();
  let bridgeListening = false;
  child.stdout.setEncoding('utf8');
  child.stderr.setEncoding('utf8');
  child.stdout.on('data', chunk => {
    stdout += chunk;
    buffer += chunk;
    while (buffer.includes('\n')) {
      const position = buffer.indexOf('\n');
      const line = buffer.slice(0, position);
      buffer = buffer.slice(position + 1);
      const message = JSON.parse(line);
      responses.get(message.id)?.(message);
    }
  });
  child.stderr.on('data', chunk => { stderr += chunk; });
  const request = (id, method, params) => new Promise((resolveRequest, rejectRequest) => {
    const timer = setTimeout(() => rejectRequest(new Error(`MCP ${method} timed out`)), 8000);
    responses.set(id, message => { clearTimeout(timer); resolveRequest(message); });
    child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
  });
  try {
    await new Promise((resolveBridge, rejectBridge) => {
      bridge.once('error', rejectBridge);
      bridge.listen(bridgePort, loopbackHost, () => {
        bridgeListening = true;
        resolveBridge();
      });
    });
    const init = await request(1, 'initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'gitvane-rotation-fixture', version: '1' },
    });
    assert.equal(init.result.serverInfo.version, '0.13.0');
    child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' })}\n`);
    const rotatedToken = rotateTokenAtPath(tokenPath);
    assert.notEqual(rotatedToken, staleToken);
    assert.equal(statSync(tokenPath).mode & 0o777, 0o600);
    const response = await request(2, 'tools/call', {
      name: 'driver_session',
      arguments: { action: 'start', host: loopbackHost, port: bridgePort },
    });
    assert.equal(response.error, undefined);
    assert.equal(response.result.isError, false);
    assert.ok(authorization.length >= 1, 'driver session must open an authenticated bridge connection');
    assert.ok(authorization.every(token => token === rotatedToken), 'bridge must receive only the current token');
    assert.equal(stdout.includes(staleToken) || stdout.includes(rotatedToken), false);
    assert.equal(stderr.includes(staleToken) || stderr.includes(rotatedToken), false);
  } finally {
    if (child.exitCode === null) child.kill('SIGTERM');
    await childExited;
    for (const socket of bridgeSockets) socket.destroy();
    if (bridgeListening) {
      await new Promise((resolveClose, rejectClose) => bridge.close(error => error ? rejectClose(error) : resolveClose()));
    }
    rmSync(fixtureGit, { recursive: true, force: true });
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

test('vite launcher frees its child port when its matching tauri ancestor exits', async () => {
  const port = await reservePort();
  const runScript = `
    const { runViteDev } = await import(${JSON.stringify(new URL('../vite-dev.mjs', import.meta.url).href)});
    await runViteDev({
      command: process.execPath,
      args: ${JSON.stringify([portHolderFixture, String(port), loopbackHost])},
      matchesTauriCommand: command => command.includes('stand-in-tauri'),
      checkBindings: () => {},
    });
  `;
  const parentScript = `
    const { spawn } = await import('node:child_process');
    const child = spawn(process.execPath, ['--input-type=module', '-e', ${JSON.stringify(runScript)}], { stdio: 'inherit' });
    child.once('exit', (code, signal) => { process.exitCode = code ?? (signal ? 1 : 0); });
  `;
  const launcher = spawn(process.execPath, ['--input-type=module', '-e', parentScript, 'stand-in-tauri'], {
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let holder;
  let completed = false;
  const exited = waitForExit(launcher);
  try {
    await waitForLine(launcher.stdout, 'LISTENING');
    assert.equal(await portIsFree(port, [loopbackHost]), false, 'child must hold the port');
    holder = findPortHolder(port);
    assert.equal(Number.isInteger(holder.pid), true, 'port lookup must populate the child pid');
    assert.notEqual(holder.pid, launcher.pid, 'port holder must be below the tauri stand-in');
    launcher.kill('SIGTERM');
    await exited;
    await waitForFreePort(port);
    await waitForProcessGone(holder.pid);
    assert.equal(await portIsFree(port, [loopbackHost]), true);
    completed = true;
  } finally {
    if (!completed) {
      launcher.kill('SIGKILL');
      if (holder) {
        try { process.kill(holder.pid, 'SIGKILL'); }
        catch (error) { if (error.code !== 'ESRCH') throw error; }
      }
    }
  }
});

test('tauri ancestor lookup distinguishes an absent match from a process table failure', () => {
  const visited = [];
  const ancestor = findTauriAncestor(30, {
    readProcess: pid => {
      visited.push(pid);
      return { pid, ppid: pid === 30 ? 20 : 1, command: 'node fixture' };
    },
    matchesTauriCommand: () => false,
  });
  assert.equal(visited.length, 2, 'fixture process ancestry must be populated');
  assert.equal(ancestor, null, 'no matching ancestor is a successful lookup');
  const cause = new Error('ps unavailable');
  assert.throws(
    () => findTauriAncestor(30, { readProcess: () => { throw cause; } }),
    error => error.cause === cause && error.message.includes('process table'),
  );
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

function reservePort() {
  return new Promise((resolvePort, rejectPort) => {
    const server = createServer();
    server.once('error', rejectPort);
    server.listen({ port: 0, host: loopbackHost }, () => {
      const address = server.address();
      if (!address || typeof address === 'string') {
        server.close();
        rejectPort(new Error('Fixture server did not receive an IP port'));
        return;
      }
      server.close(error => error ? rejectPort(error) : resolvePort(address.port));
    });
  });
}

function waitForLine(stream, expected) {
  return new Promise((resolveLine, rejectLine) => {
    let output = '';
    const timer = setTimeout(() => rejectLine(new Error(`Timed out waiting for ${expected}`)), teardownTimeoutMs);
    stream.setEncoding('utf8');
    stream.on('data', chunk => {
      output += chunk;
      if (!output.includes(expected)) return;
      clearTimeout(timer);
      resolveLine();
    });
  });
}

function waitForExit(child) {
  return new Promise((resolveExit, rejectExit) => {
    const timer = setTimeout(() => rejectExit(new Error('Timed out waiting for fixture exit')), teardownTimeoutMs);
    child.once('exit', (code, signal) => {
      clearTimeout(timer);
      resolveExit({ code, signal });
    });
  });
}

async function waitForFreePort(port) {
  const deadline = Date.now() + teardownTimeoutMs;
  while (Date.now() < deadline) {
    if (await portIsFree(port, [loopbackHost])) return;
    await new Promise(resolveWait => setTimeout(resolveWait, recheckMs));
  }
  assert.fail(`Port ${port} remained occupied after teardown`);
}

async function waitForProcessGone(pid) {
  const deadline = Date.now() + teardownTimeoutMs;
  while (Date.now() < deadline) {
    try {
      process.kill(pid, 0);
    } catch (error) {
      if (error.code === 'ESRCH') return;
      throw error;
    }
    await new Promise(resolveWait => setTimeout(resolveWait, recheckMs));
  }
  assert.fail(`Process ${pid} remained alive after teardown`);
}

async function launchFixture(port, watchedPid) {
  const args = [supervisorFixture, String(port), loopbackHost];
  if (watchedPid) args.push(String(watchedPid));
  const child = spawn(process.execPath, args, { stdio: ['ignore', 'pipe', 'pipe'] });
  await waitForLine(child.stdout, 'LISTENING');
  return child;
}

async function assertHeldThenFreed(port, teardown) {
  assert.equal(await portIsFree(port, [loopbackHost]), false, 'fixture must hold the port');
  const holder = findPortHolder(port);
  assert.equal(Number.isInteger(holder.pid), true, 'holder lookup must populate a pid');
  await teardown();
  await waitForFreePort(port);
  assert.equal(await portIsFree(port, [loopbackHost]), true);
}

const fixtureRepository = '/fixture/repository';

function viteHolder(ppid, ancestors, repository = fixtureRepository) {
  return {
    pid: 300,
    ppid,
    cmdline: [`${repository}/node_modules/vite/bin/vite.js`],
    command: 'vite',
    cwd: repository,
    ancestors,
  };
}

test('a direct orphaned dev launcher is a stale orphan', () => {
  const holder = viteHolder(400, [
    { pid: 400, ppid: 1, cmdline: ['node', 'tools/tauri-mcp/vite-dev.mjs'], command: 'node' },
    { pid: 1, ppid: 0, cmdline: ['init'], command: 'init' },
  ]);
  assert.ok(holder.ancestors.length > 0, 'fixture ancestry must populate');
  assert.equal(isStaleOrphanOfThisTool(holder, fixtureRepository), true);
});

test('an orphaned pnpm dev launcher is a stale orphan', () => {
  const holder = viteHolder(400, [
    { pid: 400, ppid: 1, cmdline: ['pnpm dev:mcp'], command: 'pnpm dev:mcp' },
    { pid: 1, ppid: 0, cmdline: ['init'], command: 'init' },
  ]);
  assert.ok(holder.ancestors.length > 0, 'fixture ancestry must populate');
  assert.equal(isStaleOrphanOfThisTool(holder, fixtureRepository), true);
});

test('an orphaned pnpm exec vite launcher is a stale orphan', () => {
  const holder = viteHolder(400, [
    { pid: 400, ppid: 1, cmdline: ['pnpm', 'exec', 'vite'], command: 'pnpm' },
    { pid: 1, ppid: 0, cmdline: ['init'], command: 'init' },
  ]);
  assert.ok(holder.ancestors.length > 0, 'fixture ancestry must populate');
  assert.equal(isStaleOrphanOfThisTool(holder, fixtureRepository), true);
});

test('a foreign process with only an init ancestor is not a stale orphan', () => {
  const holder = viteHolder(1, [
    { pid: 1, ppid: 0, cmdline: ['init'], command: 'init' },
  ], '/other/repository');
  assert.equal(isStaleOrphanOfThisTool(holder, fixtureRepository), false);
});

test('a live-parent Vite chain is not a stale orphan', () => {
  const holder = viteHolder(200, [
    { pid: 200, ppid: 150, cmdline: ['node', 'tools/tauri-mcp/dev.mjs'], command: 'node' },
    { pid: 150, ppid: 1, cmdline: ['zsh'], command: 'zsh' },
    { pid: 1, ppid: 0, cmdline: ['init'], command: 'init' },
  ]);
  assert.equal(holder.ancestors.length, 3, 'fixture ancestry must populate');
  assert.equal(isStaleOrphanOfThisTool(holder, fixtureRepository), false);
});

test('a reparented Vite of another repository is not a stale orphan', () => {
  const holder = viteHolder(400, [
    { pid: 400, ppid: 1, cmdline: ['pnpm', 'exec', 'vite'], command: 'pnpm' },
    { pid: 1, ppid: 0, cmdline: ['init'], command: 'init' },
  ], '/other/repository');
  assert.ok(holder.ancestors.length > 0, 'fixture ancestry must populate');
  assert.equal(isStaleOrphanOfThisTool(holder, fixtureRepository), false);
});

for (const signal of ['SIGTERM', 'SIGINT']) {
  test(`supervised child frees its listening port after ${signal}`, async () => {
    const port = await reservePort();
    const fixture = await launchFixture(port);
    const exited = waitForExit(fixture);
    await assertHeldThenFreed(port, async () => {
      fixture.kill(signal);
      await exited;
    });
  });
}

test('supervised child frees its listening port when the watched parent exits', async () => {
  const port = await reservePort();
  const watched = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)']);
  const fixture = await launchFixture(port, watched.pid);
  const exited = waitForExit(fixture);
  await assertHeldThenFreed(port, async () => {
    watched.kill('SIGTERM');
    await exited;
  });
});

for (const shutdown of ['SIGTERM', 'SIGINT', 'leader-exit']) {
  test(`supervision removes a stubborn listening grandchild after ${shutdown}`, async () => {
    const port = await reservePort();
    const fixture = spawn(process.execPath, [
      supervisorFixture, String(port), loopbackHost, '', 'tree',
    ], { stdio: ['ignore', 'pipe', 'pipe'] });
    let holder;
    let completed = false;
    const exited = waitForExit(fixture);
    try {
      await waitForLine(fixture.stdout, 'LISTENING');
      assert.equal(await portIsFree(port, [loopbackHost]), false);
      holder = findPortHolder(port);
      assert.ok(holder.pid > 1);
      assert.ok(holder.ppid > 1);
      assert.notEqual(holder.pid, fixture.pid);
      assert.notEqual(holder.ppid, fixture.pid, 'listener must be a grandchild');
      if (shutdown === 'leader-exit') process.kill(holder.ppid, 'SIGUSR1');
      else fixture.kill(shutdown);
      const result = await exited;
      if (shutdown === 'leader-exit') assert.equal(result.code, 0);
      await waitForFreePort(port);
      assert.equal(await portIsFree(port, [loopbackHost]), true);
      completed = true;
    } finally {
      if (!completed && holder) {
        try { process.kill(-holder.ppid, 'SIGKILL'); }
        catch (error) { if (error.code !== 'ESRCH') throw error; }
      }
      if (!completed) fixture.kill('SIGKILL');
    }
  });
}
