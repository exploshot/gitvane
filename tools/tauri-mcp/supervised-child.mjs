import { spawn } from 'node:child_process';

const killGraceMs = 5000;
const parentCheckMs = 250;

function processExists(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    if (error.code === 'ESRCH') return false;
    throw error;
  }
}

export function superviseChild(command, args, options = {}) {
  const child = spawn(command, args, {
    cwd: options.cwd,
    env: options.env,
    stdio: options.stdio ?? 'inherit',
    detached: true,
  });
  let stopping = false;
  let escalation;
  let parentCheck;

  function groupExists() {
    if (child.pid === undefined) return false;
    try {
      process.kill(-child.pid, 0);
      return true;
    } catch (error) {
      if (error.code === 'ESRCH') return false;
      throw error;
    }
  }

  function signalGroup(signal) {
    if (child.pid === undefined) return;
    try {
      process.kill(-child.pid, signal);
    } catch (error) {
      if (error.code !== 'ESRCH') throw error;
    }
  }

  function stop(signal = 'SIGTERM') {
    if (stopping) return;
    stopping = true;
    signalGroup(signal);
    escalation = setTimeout(() => {
      if (groupExists()) signalGroup('SIGKILL');
    }, options.killGraceMs ?? killGraceMs);
  }

  const signalHandlers = new Map();
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    const handler = () => stop(signal);
    signalHandlers.set(signal, handler);
    process.on(signal, handler);
  }
  if (options.watchedPid) {
    parentCheck = setInterval(() => {
      if (!processExists(options.watchedPid)) stop('SIGTERM');
    }, options.parentCheckMs ?? parentCheckMs);
  }

  const done = new Promise((resolveDone, rejectDone) => {
    child.once('error', rejectDone);
    child.once('exit', (code, signal) => resolveDone({ code, signal }));
  }).finally(() => {
    if (escalation) clearTimeout(escalation);
    if (parentCheck) clearInterval(parentCheck);
    for (const [signal, handler] of signalHandlers) process.off(signal, handler);
  });

  return { child, done, stop };
}
