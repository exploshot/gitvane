import { rotatePrivateToken, repositoryDirectory } from './runtime.mjs';
import {
  findPortHolder,
  isStaleOrphanOfThisTool,
  portHolderCommand,
  portIsFree,
} from './port-guard.mjs';
import { superviseChild } from './supervised-child.mjs';
import { runRestartLoop } from './restart-loop.mjs';
import { ensureBindingsFresh } from './vite-dev.mjs';

const DEV_PORT = 5173;
const LOOPBACK_HOSTS = ['::1', '127.0.0.1'];
const FORCE_CLEAN_FLAG = '--force-clean-stale-port';
const FORCE_CLEAN_ENV = 'GITVANE_DEV_FORCE_CLEAN_STALE_PORT';
const KILL_GRACE_MS = 5000;
const STALE_RECHECK_MS = 300;
const STALE_RECHECK_ATTEMPTS = 10;
const STOP_SIGNALS = ['SIGINT', 'SIGTERM', 'SIGHUP'];
const RESOURCE_DIRECTORY_ENV = 'GITVANE_RESOURCE_DIR';
const MACOS_PLATFORM = 'darwin';

function wantsForceClean() {
  return process.argv.includes(FORCE_CLEAN_FLAG) || process.env[FORCE_CLEAN_ENV] === '1';
}

function wait(ms) {
  return new Promise(resolvePromise => setTimeout(resolvePromise, ms));
}

function inspectCommand() {
  try {
    return portHolderCommand(DEV_PORT);
  } catch {
    return null;
  }
}

const supportedInspectCommand = inspectCommand();

function describeHolder(holder) {
  return `Port ${DEV_PORT} is already in use by pid ${holder.pid} (${holder.command}), parent pid ${holder.ppid}.`;
}

function reportUnidentifiedHolder(error) {
  console.error(`Port ${DEV_PORT} is in use but its owner could not be identified: ${error.message}`);
  const causes = [];
  const seenCauses = new Set();
  let cause = error.cause;
  while (cause !== undefined && cause !== null && !seenCauses.has(cause)) {
    seenCauses.add(cause);
    causes.push(cause instanceof Error ? cause.message : String(cause));
    cause = cause instanceof Error ? cause.cause : undefined;
  }
  if (causes.length > 0) console.error(`Reason: ${causes.join(' <- ')}`);
  if (supportedInspectCommand !== null) console.error(`Inspect it with: ${supportedInspectCommand}`);
  process.exit(1);
}

async function ensurePortFree() {
  if (await portIsFree(DEV_PORT, LOOPBACK_HOSTS)) return;
  let holder;
  try {
    holder = findPortHolder(DEV_PORT);
  } catch (error) {
    reportUnidentifiedHolder(error);
    return;
  }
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
    console.error('This looks like an orphan of a previous GitVane dev run.');
    console.error(`Re-run with ${FORCE_CLEAN_FLAG} (or ${FORCE_CLEAN_ENV}=1) to terminate it automatically,`);
    console.error(`or clear it yourself: kill ${holder.pid}`);
  } else {
    console.error(`Clear it with: kill ${holder.pid}   (kill -9 ${holder.pid} if it does not respond)`);
    if (supportedInspectCommand !== null) console.error(`Inspect it with: ${supportedInspectCommand}`);
  }
  process.exit(1);
}

let launch = null;
let stopping = false;

function abandonLaunch(error) {
  stopping = true;
  if (launch !== null) launch.stop();
  console.error(`The GitVane dev launch failed: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}

async function spawnDevServer() {
  const macosResources = process.platform === MACOS_PLATFORM
    ? { [RESOURCE_DIRECTORY_ENV]: process.env[RESOURCE_DIRECTORY_ENV] ?? repositoryDirectory }
    : {};
  launch = superviseChild(
    'pnpm',
    ['exec', 'tauri', 'dev', '--features', 'mcp-bridge', '--config', 'src-tauri/tauri.mcp.conf.json'],
    {
      cwd: repositoryDirectory,
      stdio: 'inherit',
      env: {
        ...process.env,
        ...macosResources,
        GITVANE_MCP_ENABLED: '1',
        GITVANE_MCP_TOKEN: rotatePrivateToken(),
      },
      killGraceMs: KILL_GRACE_MS,
    },
  );
  return launch.done;
}

for (const signal of STOP_SIGNALS) {
  process.on(signal, () => { stopping = true; });
}

process.on('uncaughtException', abandonLaunch);
process.on('unhandledRejection', abandonLaunch);

try {
  ensureBindingsFresh();
  await ensurePortFree();
  const result = await runRestartLoop(spawnDevServer, () => stopping);
  if (result) process.exitCode = result.code ?? (result.signal ? 1 : 0);
} catch (error) {
  abandonLaunch(error);
}
