export const FAILURE_DRAIN_MS = 250
export const VERIFY_TIMEOUT_MS = 30 * 60 * 1000

const OUTPUT_SEPARATOR = '\n\n'

function failureDetail(cause: unknown): string {
  if (typeof cause === 'object' && cause !== null
    && 'stdout' in cause && 'stderr' in cause
    && typeof cause.stdout === 'string' && typeof cause.stderr === 'string') {
    return [String(cause), cause.stdout, cause.stderr].join(OUTPUT_SEPARATOR)
  }
  return String(cause)
}

export function verifyLanes(
  lanes: Array<{ name: string; run: () => Promise<string> }>,
  options: { failureDrainMs?: number; timeoutMs?: number } = {},
): Promise<string> {
  const { failureDrainMs = FAILURE_DRAIN_MS, timeoutMs = VERIFY_TIMEOUT_MS } = options
  if (lanes.length === 0 || new Set(lanes.map(lane => lane.name)).size !== lanes.length) {
    return Promise.reject(new Error('Verification requires nonempty, uniquely named lanes'))
  }
  if (!Number.isFinite(failureDrainMs) || failureDrainMs < 0
    || !Number.isFinite(timeoutMs) || timeoutMs <= 0) {
    return Promise.reject(new Error('Verification deadlines must be finite and nonnegative'))
  }
  return new Promise((resolve, reject) => {
    const output = new Map<string, string>()
    const pending = new Set(lanes.map(lane => lane.name))
    let failed = false
    let finished = false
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

    for (const { name, run } of lanes) {
      Promise.resolve().then(run).then(value => {
        if (finished) return
        output.set(name, `[${name}]\n${value}`)
        pending.delete(name)
        if (pending.size === 0) finish('INCOMPLETE')
      }, cause => {
        if (finished) return
        output.set(name, `[${name}] FAILED\n${failureDetail(cause)}`)
        pending.delete(name)
        if (!failed) {
          failed = true
          failureTimer = setTimeout(() => finish('INCOMPLETE'), failureDrainMs)
        }
        if (pending.size === 0) finish('INCOMPLETE')
      })
    }
  })
}
