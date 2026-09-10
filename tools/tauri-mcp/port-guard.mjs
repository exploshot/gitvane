import { readdirSync, readFileSync, readlinkSync } from 'node:fs';
import { createServer } from 'node:net';

const listenState = '0A';
const procRoot = '/proc';

function hexPort(line) {
  const [, localAddress] = line.trim().split(/\s+/);
  return parseInt(localAddress.split(':')[1], 16);
}

function isListening(line) {
  const fields = line.trim().split(/\s+/);
  return fields[3] === listenState;
}

function inodesForPort(port) {
  const inodes = new Set();
  for (const table of ['tcp', 'tcp6']) {
    let body;
    try {
      body = readFileSync(`${procRoot}/net/${table}`, 'utf8');
    } catch {
      continue;
    }
    for (const line of body.split('\n').slice(1)) {
      if (!line.trim() || !isListening(line) || hexPort(line) !== port) continue;
      inodes.add(line.trim().split(/\s+/)[9]);
    }
  }
  return inodes;
}

function pidsWithFdInodes() {
  let entries;
  try {
    entries = readdirSync(procRoot, { withFileTypes: true });
  } catch {
    return [];
  }
  return entries.filter(entry => entry.isDirectory() && /^\d+$/.test(entry.name)).map(entry => entry.name);
}

function ownedInode(pid, inodes) {
  let fds;
  try {
    fds = readdirSync(`${procRoot}/${pid}/fd`);
  } catch {
    return false;
  }
  for (const fd of fds) {
    let target;
    try {
      target = readlinkSync(`${procRoot}/${pid}/fd/${fd}`);
    } catch {
      continue;
    }
    const match = /^socket:\[(\d+)\]$/.exec(target);
    if (match && inodes.has(match[1])) return true;
  }
  return false;
}

function processDetails(pid) {
  let ppid = null;
  try {
    const stat = readFileSync(`${procRoot}/${pid}/stat`, 'utf8');
    const afterComm = stat.slice(stat.lastIndexOf(')') + 2).trim().split(/\s+/);
    ppid = parseInt(afterComm[1], 10);
  } catch {
    ppid = null;
  }
  let cmdline = [];
  try {
    cmdline = readFileSync(`${procRoot}/${pid}/cmdline`, 'utf8').split('\0').filter(Boolean);
  } catch {
    cmdline = [];
  }
  let cwd = null;
  try {
    cwd = readlinkSync(`${procRoot}/${pid}/cwd`);
  } catch {
    cwd = null;
  }
  return { pid: parseInt(pid, 10), ppid, cmdline, cwd, command: cmdline.join(' ') };
}

export function findPortHolder(port) {
  const inodes = inodesForPort(port);
  if (inodes.size === 0) return null;
  for (const pid of pidsWithFdInodes()) {
    if (ownedInode(pid, inodes)) return processDetails(pid);
  }
  return null;
}

export function isStaleOrphanOfThisTool(holder, repositoryDirectory) {
  if (!holder || holder.ppid !== 1) return false;
  const runsVite = holder.cmdline.some(arg => /\/vite\/bin\/vite\.js$/.test(arg));
  if (!runsVite) return false;
  return holder.cwd === repositoryDirectory || holder.cmdline.some(arg => arg.includes(repositoryDirectory));
}

function probeHost(port, host) {
  return new Promise(resolvePromise => {
    const server = createServer();
    server.once('error', error => resolvePromise(error.code === 'EADDRINUSE' ? 'in-use' : 'free'));
    server.once('listening', () => server.close(() => resolvePromise('free')));
    server.listen({ port, host, exclusive: true });
  });
}

export async function portIsFree(port, hosts) {
  for (const host of hosts) {
    if ((await probeHost(port, host)) === 'in-use') return false;
  }
  return true;
}
