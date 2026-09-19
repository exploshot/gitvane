import { spawn } from 'node:child_process';

const killGraceMs = 5000;
const parentCheckMs = 250;
const groupCheckMs = 25;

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
  let cleanup;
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
    if (cleanup) return cleanup;
    cleanup = new Promise((resolveCleanup, rejectCleanup) => {
      let poll;
      let escalation;
      const finish = error => {
        clearInterval(poll);
        clearTimeout(escalation);
        if (error) rejectCleanup(error);
        else resolveCleanup();
      };
      try {
        signalGroup(signal);
        if (!groupExists()) {
          resolveCleanup();
          return;
        }
        poll = setInterval(() => {
          try {
            if (!groupExists()) finish();
          } catch (error) {
            finish(error);
          }
        }, groupCheckMs);
        escalation = setTimeout(() => {
          try {
            if (groupExists()) signalGroup('SIGKILL');
            finish();
          } catch (error) {
            finish(error);
          }
        }, options.killGraceMs ?? killGraceMs);
      } catch (error) {
        finish(error);
      }
    });
    return cleanup;
  }

  let rejectSupervision;
  const failed = new Promise((_, reject) => { rejectSupervision = reject; });
  const requestStop = signal => { stop(signal).catch(rejectSupervision); };

  const signalHandlers = new Map();
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    const handler = () => requestStop(signal);
    signalHandlers.set(signal, handler);
    process.on(signal, handler);
  }
  if (options.watchedPid) {
    parentCheck = setInterval(() => {
      try {
        if (!processExists(options.watchedPid)) requestStop('SIGTERM');
      } catch (error) {
        requestStop('SIGTERM');
        rejectSupervision(error);
      }
    }, options.parentCheckMs ?? parentCheckMs);
  }

  const exited = new Promise((resolveExit, rejectExit) => {
    child.once('error', rejectExit);
    child.once('exit', (code, signal) => resolveExit({ code, signal }));
  });
  const done = Promise.race([exited, failed]).then(async result => {
    await stop();
    return result;
  }, async error => {
    await stop();
    throw error;
  }).finally(() => {
    if (parentCheck) clearInterval(parentCheck);
    for (const [signal, handler] of signalHandlers) process.off(signal, handler);
  });

  return { child, done, stop: requestStop };
}
