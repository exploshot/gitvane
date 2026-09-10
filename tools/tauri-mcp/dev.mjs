import { spawn } from 'node:child_process';
import { privateToken, repositoryDirectory } from './runtime.mjs';
import { findPortHolder, isStaleOrphanOfThisTool, portIsFree } from './port-guard.mjs';

const DEV_PORT = 5173;
const LOOPBACK_HOSTS = ['::1', '127.0.0.1'];
const FORCE_CLEAN_FLAG = '--force-clean-stale-port';
const FORCE_CLEAN_ENV = 'GITVANE_DEV_FORCE_CLEAN_STALE_PORT';
const KILL_GRACE_MS = 5000;
const STALE_RECHECK_MS = 300;
const STALE_RECHECK_ATTEMPTS = 10;

function wantsForceClean() {
  return process.argv.includes(FORCE_CLEAN_FLAG) || process.env[FORCE_CLEAN_ENV] === '1';
}

function wait(ms) {
  return new Promise(resolvePromise => setTimeout(resolvePromise, ms));
}

function describeHolder(holder) {
  if (!holder) return `Port ${DEV_PORT} is already in use, but the holding process could not be identified (no /proc access).`;
  return `Port ${DEV_PORT} is already in use by pid ${holder.pid} (${holder.command || '?'}), parent pid ${holder.ppid ?? '?'}.`;
}

async function ensurePortFree() {
  if (await portIsFree(DEV_PORT, LOOPBACK_HOSTS)) return;
  const holder = findPortHolder(DEV_PORT);
  console.error(describeHolder(holder));
  const staleOrphan = isStaleOrphanOfThisTool(holder, repositoryDirectory);
  if (staleOrphan && wantsForceClean()) {
    console.error(`Stale orphan of tools/tauri-mcp/dev.mjs; killing pid ${holder.pid} (SIGTERM) [NGG-275].`);
    try {
      process.kill(holder.pid, 'SIGTERM');
    } catch (error) {
      if (error.code !== 'ESRCH') throw error;
    }
    for (let attempt = 0; attempt < STALE_RECHECK_ATTEMPTS; attempt += 1) {
      await wait(STALE_RECHECK_MS);
      if (await portIsFree(DEV_PORT, LOOPBACK_HOSTS)) return;
    }
    console.error(`Port ${DEV_PORT} is still occupied after SIGTERM; clear it yourself: kill -9 ${holder.pid}`);
    process.exit(1);
  }
  if (staleOrphan) {
    console.error(`This looks like an orphan of a previous dev.mjs run (parent pid 1, same vite binary and repo).`);
    console.error(`Re-run with ${FORCE_CLEAN_FLAG} (or ${FORCE_CLEAN_ENV}=1) to terminate it automatically,`);
    console.error(`or clear it yourself: kill ${holder ? holder.pid : '<pid>'}`);
  } else if (holder) {
    console.error(`Clear it with: kill ${holder.pid}   (kill -9 ${holder.pid} if it does not respond)`);
  } else {
    console.error(`Identify and clear it yourself, e.g.: ss -ltnp 'sport = :${DEV_PORT}'`);
  }
  process.exit(1);
}

function spawnDevServer() {
  const child = spawn(
    'pnpm',
    ['exec', 'tauri', 'dev', '--features', 'mcp-bridge', '--config', 'src-tauri/tauri.mcp.conf.json'],
    {
      cwd: repositoryDirectory,
      stdio: 'inherit',
      detached: true,
      env: { ...process.env, GITVANE_MCP_ENABLED: '1', GITVANE_MCP_TOKEN: privateToken() },
    },
  );

  let torndown = false;

  function groupAlive() {
    if (child.pid === undefined) return false;
    try {
      process.kill(-child.pid, 0);
      return true;
    } catch {
      return false;
    }
  }

  function killGroup(signal) {
    if (child.pid === undefined) return;
    try {
      process.kill(-child.pid, signal);
    } catch (error) {
      if (error.code !== 'ESRCH') throw error;
    }
  }

  function teardown(signal) {
    if (torndown) return;
    torndown = true;
    killGroup(signal);
    const escalate = setTimeout(() => {
      if (groupAlive()) killGroup('SIGKILL');
    }, KILL_GRACE_MS);
    child.once('exit', () => {
      if (!groupAlive()) clearTimeout(escalate);
    });
  }

  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    process.on(signal, () => teardown(signal));
  }
  process.on('exit', () => teardown('SIGTERM'));
  process.on('uncaughtException', error => {
    console.error(error);
    teardown('SIGTERM');
    process.exitCode = 1;
  });

  child.on('error', error => {
    console.error(error.message);
    process.exitCode = 1;
  });
  child.on('exit', (code, signal) => {
    process.exitCode = code ?? (signal ? 1 : 0);
  });
}

await ensurePortFree();
spawnDevServer();
