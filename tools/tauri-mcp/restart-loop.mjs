const DEFAULT_RESTART_DELAY_MS = 1000;

function wait(ms) {
  return new Promise(resolvePromise => setTimeout(resolvePromise, ms));
}

export async function runRestartLoop(
  start,
  shouldStop,
  restartDelayMs = DEFAULT_RESTART_DELAY_MS,
) {
  let result;
  while (!shouldStop()) {
    result = await start();
    if (!shouldStop()) await wait(restartDelayMs);
  }
  return result;
}
