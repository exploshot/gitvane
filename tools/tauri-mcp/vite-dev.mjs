import { execFileSync } from 'node:child_process';
import { superviseChild } from './supervised-child.mjs';

const initPid = 1;
const parentCheckMs = 250;
const tauriCommand = /(?:^|\/)tauri(?:\.js)?\s+dev(?:\s|$)/;
const commandEnvironment = 'GITVANE_VITE_DEV_COMMAND';
const argumentsEnvironment = 'GITVANE_VITE_DEV_ARGUMENTS';
let launch = null;

function abandonLaunch(error) {
  if (launch !== null) launch.stop();
  console.error(`Vite launch failed: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}

process.on('uncaughtException', abandonLaunch);
process.on('unhandledRejection', abandonLaunch);

function processDetails(pid) {
  try {
    const output = execFileSync('ps', ['-p', String(pid), '-o', 'ppid=', '-o', 'command='], {
      encoding: 'utf8',
    }).trim();
    const match = /^(\d+)\s+(.+)$/.exec(output);
    if (!match) return null;
    return { pid: Number(pid), ppid: Number(match[1]), command: match[2] };
  } catch {
    return null;
  }
}

function findTauriAncestor(pid) {
  const visited = new Set();
  let currentPid = pid;
  while (currentPid > 0 && currentPid !== initPid && !visited.has(currentPid)) {
    visited.add(currentPid);
    const current = processDetails(currentPid);
    if (current === null) return null;
    if (tauriCommand.test(current.command)) return current.pid;
    currentPid = current.ppid;
  }
  return null;
}

const watchedPid = findTauriAncestor(process.ppid);
const command = process.env[commandEnvironment] ?? 'pnpm';
const args = process.env[argumentsEnvironment]
  ? JSON.parse(process.env[argumentsEnvironment])
  : ['exec', 'vite'];

launch = superviseChild(command, args, {
  stdio: 'inherit',
  watchedPid,
  parentCheckMs,
});

launch.done.then(({ code, signal }) => {
  process.exitCode = code ?? (signal ? 1 : 0);
}).catch(error => {
  console.error(`Vite launch failed: ${error.message}`);
  process.exitCode = 1;
});
