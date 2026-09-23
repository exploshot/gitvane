import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, readlinkSync } from 'node:fs';
import { createServer } from 'node:net';

const listenState = '0A';
const procRoot = '/proc';
const initPid = 1;
const maximumAncestryDepth = 64;
const supportedPlatforms = new Set(['darwin', 'linux']);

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
  let readableTables = 0;
  const failures = [];
  for (const table of ['tcp', 'tcp6']) {
    let body;
    try {
      body = readFileSync(`${procRoot}/net/${table}`, 'utf8');
      readableTables += 1;
    } catch (error) {
      failures.push(error);
      continue;
    }
    for (const line of body.split('\n').slice(1)) {
      if (!line.trim() || !isListening(line) || hexPort(line) !== port) continue;
      inodes.add(line.trim().split(/\s+/)[9]);
    }
  }
  if (readableTables === 0) {
    throw new AggregateError(failures, 'No Linux TCP socket table could be read');
  }
  return inodes;
}

function pidsWithFdInodes() {
  return readdirSync(procRoot, { withFileTypes: true })
    .filter(entry => entry.isDirectory() && /^\d+$/.test(entry.name))
    .map(entry => entry.name);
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

function procProcessDetails(pid, includeCwd) {
  const stat = readFileSync(`${procRoot}/${pid}/stat`, 'utf8');
  const afterComm = stat.slice(stat.lastIndexOf(')') + 2).trim().split(/\s+/);
  const cmdline = readFileSync(`${procRoot}/${pid}/cmdline`, 'utf8').split('\0').filter(Boolean);
  const details = {
    pid: parseInt(pid, 10),
    ppid: parseInt(afterComm[1], 10),
    cmdline,
    command: cmdline.join(' '),
  };
  return includeCwd ? { ...details, cwd: readlinkSync(`${procRoot}/${pid}/cwd`) } : details;
}

function psProcessDetails(pid) {
  const output = execFileSync('ps', ['-p', String(pid), '-o', 'ppid=', '-o', 'command='], {
    encoding: 'utf8',
  }).trim();
  const match = /^(\d+)\s+(.+)$/.exec(output);
  if (!match) throw new Error(`ps did not return process ${pid}`);
  return {
    pid: Number(pid),
    ppid: Number(match[1]),
    cmdline: [match[2]],
    command: match[2],
  };
}

function darwinCwd(pid) {
  let output;
  try {
    output = execFileSync('lsof', ['-nP', '-a', '-p', String(pid), '-d', 'cwd', '-Fn'], {
      encoding: 'utf8',
    });
  } catch (error) {
    throw new Error(`lsof could not identify the cwd for process ${pid}`, { cause: error });
  }
  const cwd = output.split('\n').find(line => line.startsWith('n'))?.slice(1);
  if (!cwd) throw new Error(`lsof did not return the cwd for process ${pid}`);
  return cwd;
}

function processDetails(pid, includeCwd = false) {
  if (process.platform === 'linux') return procProcessDetails(pid, includeCwd);
  if (process.platform === 'darwin') {
    const details = psProcessDetails(pid);
    return includeCwd ? { ...details, cwd: darwinCwd(pid) } : details;
  }
  throw new Error(`Port holder lookup is unsupported on ${process.platform}`);
}

function withAncestry(holder) {
  const ancestors = [];
  const visited = new Set([holder.pid]);
  let pid = holder.ppid;
  for (let depth = 0; depth < maximumAncestryDepth; depth += 1) {
    if (visited.has(pid)) throw new Error(`Process ancestry contains a cycle at pid ${pid}`);
    visited.add(pid);
    const ancestor = processDetails(pid);
    ancestors.push(ancestor);
    if (ancestor.pid === initPid) return { ...holder, ancestors };
    pid = ancestor.ppid;
  }
  throw new Error(`Process ancestry for pid ${holder.pid} did not reach init`);
}

function linuxPortHolder(port) {
  const inodes = inodesForPort(port);
  if (inodes.size === 0) throw new Error(`No listening socket inode found for port ${port}`);
  for (const pid of pidsWithFdInodes()) {
    if (ownedInode(pid, inodes)) return withAncestry(procProcessDetails(pid, true));
  }
  throw new Error(`No process owns the listening socket for port ${port}`);
}

export function parseLsofPortOutput(output) {
  const processes = [];
  let current;
  let socket;
  for (const line of output.split('\n')) {
    if (line.startsWith('p')) {
      current = { pid: Number(line.slice(1)), sockets: [] };
      processes.push(current);
      socket = undefined;
    } else if (line.startsWith('c') && current) {
      current.commandName = line.slice(1);
    } else if (line.startsWith('f') && current) {
      socket = { fd: line.slice(1) };
      current.sockets.push(socket);
    } else if (line.startsWith('n') && current) {
      if (socket) socket.name = line.slice(1);
    }
  }
  if (processes.length === 0) throw new Error('lsof returned no process records');
  for (const entry of processes) {
    if (!Number.isSafeInteger(entry.pid) || entry.pid < 1 || !entry.commandName
      || entry.sockets.length === 0 || entry.sockets.some(item => !item.fd || !item.name)) {
      throw new Error('lsof returned incomplete process data');
    }
  }
  return processes;
}

function lsofProcessesForPort(port) {
  let output;
  try {
    output = execFileSync('lsof', ['-nP', `-iTCP:${port}`, '-sTCP:LISTEN', '-F', 'pcfn'], {
      encoding: 'utf8',
    });
  } catch (error) {
    throw new Error(`lsof could not identify the listener on port ${port}`, { cause: error });
  }
  return parseLsofPortOutput(output);
}

function darwinPortHolder(port) {
  const holders = lsofProcessesForPort(port);
  const holder = holders[0];
  try {
    return withAncestry({ ...psProcessDetails(holder.pid), cwd: darwinCwd(holder.pid) });
  } catch (error) {
    throw new Error(`Could not identify process ${holder.pid} on port ${port}`, { cause: error });
  }
}

export function findPortHolder(port) {
  if (!supportedPlatforms.has(process.platform)) {
    throw new Error(`Port holder lookup is unsupported on ${process.platform}`);
  }
  return process.platform === 'linux' ? linuxPortHolder(port) : darwinPortHolder(port);
}

export function portHolderCommand(port) {
  if (process.platform === 'darwin') return `lsof -nP -iTCP:${port} -sTCP:LISTEN`;
  if (process.platform === 'linux') return `ss -ltnp 'sport = :${port}'`;
  throw new Error(`No port holder command is configured for ${process.platform}`);
}

export function isStaleOrphanOfThisTool(holder, repositoryDirectory) {
  const runsVite = holder.cmdline.some(arg => arg.includes('/vite/bin/vite.js'));
  if (!runsVite) return false;
  const belongsToRepository = holder.cwd === repositoryDirectory
    || holder.cmdline.some(arg => arg.includes(repositoryDirectory));
  if (!belongsToRepository) return false;
  const ancestry = [{ pid: holder.pid, ppid: holder.ppid, cmdline: holder.cmdline }, ...holder.ancestors];
  const visited = new Set();
  if (ancestry.length > maximumAncestryDepth + 1 || ancestry.some((ancestor, index) => {
    if (visited.has(ancestor.pid)) return true;
    visited.add(ancestor.pid);
    return index < ancestry.length - 1 && ancestor.ppid !== ancestry[index + 1].pid;
  })) return false;
  if (ancestry.at(-1)?.pid !== initPid) return false;
  const hasLiveTauriAncestor = holder.ancestors.some(ancestor =>
    ancestor.pid !== initPid && /(?:^|\s|\/)tauri(?:\.js)?\s+dev(?:\s|$)/.test(ancestor.command),
  );
  if (hasLiveTauriAncestor) return false;
  return ancestry.some(ancestor => ancestor.ppid === initPid && isOwnDevLauncher(ancestor));
}

function isOwnDevLauncher(processDetails) {
  const command = processDetails.cmdline.join(' ');
  const scriptLaunch = /(?:^|\s)(?:node|\S*\/node)\s+(?:\.\/)?tools\/tauri-mcp\/(?:vite-dev|dev)\.mjs(?:\s|$)/;
  const packageLaunch = /(?:^|\s)pnpm\s+(?:(?:run\s+)?dev(?::mcp)?|exec\s+vite)(?:\s|$)/;
  return scriptLaunch.test(command) || packageLaunch.test(command);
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
