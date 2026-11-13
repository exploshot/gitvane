export const FAILURE_DRAIN_MS = 250
export const VERIFY_TIMEOUT_MS = 45 * 60 * 1000

const OUTPUT_SEPARATOR = '\n\n'
export const STALE_ENGINE_REFERENCE = 'engine stale reference'
const STALE_ENGINE_REFERENCE_PATTERN = /\b[0-9a-z]{25}: not found\b/

function failureDetail(cause: unknown): string {
  if (typeof cause === 'object' && cause !== null
    && 'stdout' in cause && 'stderr' in cause
    && typeof cause.stdout === 'string' && typeof cause.stderr === 'string') {
    return [String(cause), cause.stdout, cause.stderr].join(OUTPUT_SEPARATOR)
  }
  return String(cause)
}

async function runRetryingStaleReference(run: () => Promise<string>): Promise<string> {
  for (let attempt = 0; ; attempt += 1) {
    try {
      return await run()
    } catch (cause) {
      const detail = failureDetail(cause)
      if (!STALE_ENGINE_REFERENCE_PATTERN.test(detail)) throw cause
      if (attempt > 0) throw new Error(`${STALE_ENGINE_REFERENCE}: ${detail}`)
    }
  }
}

export function verifyLanes(
  lanes: Array<{ name: string; run: () => Promise<string> }>,
  options: { failureDrainMs?: number; timeoutMs?: number; maxConcurrent: number; reportAll?: boolean },
): Promise<string> {
  const {
    failureDrainMs = FAILURE_DRAIN_MS,
    timeoutMs = VERIFY_TIMEOUT_MS,
    maxConcurrent,
    reportAll = false,
  } = options
  if (lanes.length === 0 || new Set(lanes.map(lane => lane.name)).size !== lanes.length) {
    return Promise.reject(new Error('Verification requires nonempty, uniquely named lanes'))
  }
  if (!Number.isFinite(failureDrainMs) || failureDrainMs < 0
    || !Number.isFinite(timeoutMs) || timeoutMs <= 0) {
    return Promise.reject(new Error('Verification deadlines must be finite and nonnegative'))
  }
  if (!Number.isSafeInteger(maxConcurrent) || maxConcurrent <= 0) {
    return Promise.reject(new Error('Verification concurrency must be a positive safe integer'))
  }
  return new Promise((resolve, reject) => {
    const output = new Map<string, string>()
    const pending = new Set(lanes.map(lane => lane.name))
    let failed = false
    let finished = false
    let active = 0
    const queued = lanes.values()
    let failureTimer: ReturnType<typeof setTimeout> | undefined
    const deadline = setTimeout(() => finish('TIMED OUT'), timeoutMs)

    function finish(pendingState: string) {
      if (finished) return
      finished = true
      clearTimeout(deadline)
      clearTimeout(failureTimer)
      const report = lanes.map(({ name }) => pending.has(name)
        ? `[${name}] ${pendingState}: verification ended before this lane settled`
        : output.get(name)).join(OUTPUT_SEPARATOR)
      if (failed || pending.size > 0) reject(new Error(report))
      else resolve(report)
    }

    function schedule() {
      while (!finished && (!failed || reportAll) && active < maxConcurrent) {
        const next = queued.next()
        if (next.done) return
        const { name, run } = next.value
        active += 1
        Promise.resolve().then(() => runRetryingStaleReference(run)).then(value => {
          if (finished) return
          active -= 1
          output.set(name, reportAll ? `[${name}] PASSED\n${value}` : `[${name}]\n${value}`)
          pending.delete(name)
          if (pending.size === 0) finish('INCOMPLETE')
          else if (!reportAll && failed && active === 0) finish('INCOMPLETE')
          else schedule()
        }, cause => {
          if (finished) return
          active -= 1
          output.set(name, `[${name}] FAILED\n${failureDetail(cause)}`)
          pending.delete(name)
          if (!failed && !reportAll) failureTimer = setTimeout(() => finish('INCOMPLETE'), failureDrainMs)
          failed = true
          if (reportAll) {
            if (pending.size === 0) finish('INCOMPLETE')
            else schedule()
          } else if (active === 0) finish('INCOMPLETE')
        })
      }
    }
    schedule()
  })
}
