export const FAILURE_DRAIN_MS = 250
const MS_PER_MINUTE = 60 * 1000
export const DEFAULT_VERIFY_MINUTES = 30
export const MAX_VERIFY_MINUTES = DEFAULT_VERIFY_MINUTES
export const MAX_OUTSIDE_VERIFY_MINUTES = 90
export const VERIFY_TIMEOUT_MS = DEFAULT_VERIFY_MINUTES * MS_PER_MINUTE

function boundedTimeoutMs(minutes: number, maximum: number): number {
  if (!Number.isSafeInteger(minutes) || minutes <= 0 || minutes > maximum) {
    throw new Error(`Gate verify minutes must be a positive safe integer up to ${maximum}`)
  }
  return minutes * MS_PER_MINUTE
}

export const verifyTimeoutMs = (minutes: number): number => boundedTimeoutMs(minutes, MAX_VERIFY_MINUTES)
export const outsideTimeoutMs = (minutes: number): number => boundedTimeoutMs(minutes, MAX_OUTSIDE_VERIFY_MINUTES)

const OUTPUT_SEPARATOR = '\n\n'
export const STALE_ENGINE_REFERENCE = 'engine stale reference'
export const STALE_ENGINE_RECOVERY = 'restart the Dagger engine; retrying does not help'
const STALE_ENGINE_REFERENCE_PATTERN = /\b([0-9a-z]{25}): not found\b/

class VerificationReport extends Error {}

function failureDetail(cause: unknown): string {
  if (cause instanceof VerificationReport) return String(cause)
  if (typeof cause === 'object' && cause !== null
    && 'stdout' in cause && 'stderr' in cause
    && typeof cause.stdout === 'string' && typeof cause.stderr === 'string') {
    return [String(cause), cause.stdout, cause.stderr].join(OUTPUT_SEPARATOR)
  }
  const stale = STALE_ENGINE_REFERENCE_PATTERN.exec(String(cause))
  if (stale !== null) return `${STALE_ENGINE_REFERENCE}: ${stale[1]}${OUTPUT_SEPARATOR}${STALE_ENGINE_RECOVERY}`
  return String(cause)
}

export function limitConcurrency(limit: number): <T>(run: () => Promise<T>) => Promise<T> {
  let active = 0
  const waiting: Array<() => void> = []
  return async run => {
    if (active >= limit) await new Promise<void>(resolve => waiting.push(resolve))
    else active += 1
    try {
      return await run()
    } finally {
      const next = waiting.shift()
      if (next === undefined) active -= 1
      else next()
    }
  }
}

export function verifyLanes(
  lanes: Array<{ name: string; run: () => Promise<string> }>,
  options: { failureDrainMs?: number; timeoutMs?: number; maxConcurrent: number; reportAll?: boolean; unboundedNames?: ReadonlySet<string>; fatalNames?: ReadonlySet<string> },
): Promise<string> {
  const {
    failureDrainMs = FAILURE_DRAIN_MS,
    timeoutMs = VERIFY_TIMEOUT_MS,
    maxConcurrent,
    reportAll = false,
    unboundedNames = new Set<string>(),
    fatalNames = new Set<string>(),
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
    let slotted = 0
    const unbounded = lanes.filter(lane => unboundedNames.has(lane.name))
    const queued = lanes.filter(lane => !unboundedNames.has(lane.name)).values()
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
      if (failed || pending.size > 0) reject(new VerificationReport(report))
      else resolve(report)
    }

    function launch({ name, run }: { name: string; run: () => Promise<string> }, bounded: boolean) {
      active += 1
      if (bounded) slotted += 1
      Promise.resolve().then(run).then(value => {
        if (finished) return
        active -= 1
        if (bounded) slotted -= 1
        output.set(name, reportAll ? `[${name}] PASSED\n${value}` : `[${name}]\n${value}`)
        pending.delete(name)
        if (pending.size === 0) finish('INCOMPLETE')
        else if (!reportAll && failed && active === 0) finish('INCOMPLETE')
        else schedule()
      }, cause => {
        if (finished) return
        active -= 1
        if (bounded) slotted -= 1
        output.set(name, `[${name}] FAILED\n${failureDetail(cause)}`)
        pending.delete(name)
        if (!failed && !reportAll) failureTimer = setTimeout(() => finish('INCOMPLETE'), failureDrainMs)
        failed = true
        if (fatalNames.has(name)) finish('INCOMPLETE')
        else if (reportAll) {
          if (pending.size === 0) finish('INCOMPLETE')
          else schedule()
        } else if (active === 0) finish('INCOMPLETE')
      })
    }

    function schedule() {
      for (const lane of unbounded.splice(0)) {
        launch(lane, false)
      }
      while (!finished && (!failed || reportAll) && slotted < maxConcurrent) {
        const next = queued.next()
        if (next.done) return
        launch(next.value, true)
      }
    }
    schedule()
  })
}
