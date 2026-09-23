import { execFileSync } from 'node:child_process';
import { superviseChild } from './supervised-child.mjs';

const initPid = 1;
const parentCheckMs = 250;
const tauriCommand = /(?:^|\/)tauri(?:\.js)?\s+dev(?:\s|$)/;

function processDetails(pid) {
  const output = execFileSync('ps', ['-p', String(pid), '-o', 'ppid=', '-o', 'command='], {
    encoding: 'utf8',
  }).trim();
  const match = /^(\d+)\s+(.+)$/.exec(output);
  if (!match) throw new Error(`ps did not return process ${pid}`);
  return { pid: Number(pid), ppid: Number(match[1]), command: match[2] };
}

function findTauriAncestor(pid) {
  let current = processDetails(pid);
  while (current.pid !== initPid) {
    if (tauriCommand.test(current.command)) return current.pid;
    current = processDetails(current.ppid);
  }
  return null;
}

const watchedPid = findTauriAncestor(process.ppid);
const launch = superviseChild('pnpm', ['exec', 'vite'], {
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
