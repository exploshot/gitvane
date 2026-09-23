import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { superviseChild } from './supervised-child.mjs';

const initPid = 1;
const parentCheckMs = 250;
const defaultTauriCommand = /(?:^|\/)tauri(?:\.js)?\s+dev(?:\s|$)/;

function processDetails(pid) {
  let output;
  try {
    output = execFileSync('ps', ['-p', String(pid), '-o', 'ppid=', '-o', 'command='], {
      encoding: 'utf8',
    }).trim();
  } catch (cause) {
    throw new Error(`Could not read the process table for pid ${pid}: ${cause.message}`, { cause });
  }
  const match = /^(\d+)\s+(.+)$/.exec(output);
  if (!match) throw new Error(`Could not read the process table for pid ${pid}: invalid ps output`);
  return { pid: Number(pid), ppid: Number(match[1]), command: match[2] };
}

export function findTauriAncestor(
  pid,
  { matchesTauriCommand = command => defaultTauriCommand.test(command), readProcess = processDetails } = {},
) {
  const visited = new Set();
  let currentPid = pid;
  while (currentPid > 0 && currentPid !== initPid && !visited.has(currentPid)) {
    visited.add(currentPid);
    const current = readProcess(currentPid);
    if (matchesTauriCommand(current.command)) return current.pid;
    currentPid = current.ppid;
  }
  return null;
}

export async function runViteDev({
  command = 'pnpm',
  args = ['exec', 'vite'],
  matchesTauriCommand,
} = {}) {
  const watchedPid = findTauriAncestor(process.ppid, { matchesTauriCommand });
  const launch = superviseChild(command, args, {
    stdio: 'inherit',
    watchedPid,
    parentCheckMs,
  });
  const { code, signal } = await launch.done;
  process.exitCode = code ?? (signal ? 1 : 0);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runViteDev().catch(error => {
    console.error(`Vite launch failed: ${error.message}`);
    process.exitCode = 1;
  });
}
