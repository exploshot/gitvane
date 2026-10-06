import { expect, it } from 'vitest'
import { isWorkerOutput, isWorkerProfiles } from '@/composables/remoteWorkerEvents'
import { WORKER_LIMITS } from '@/constants/remoteWorkers'

const frame = { origin: { endpoint: 'remote://repo', sessionId: 'session-123456789', incarnation: 'incarnation-123456', grantId: 'grant-12345678901' }, leaseId: '0123456789abcdef0123456789abcdef', sequence: 1, update: { kind: 'chunk', stream: 'stdout', text: '<script>untrusted</script>' } }
it('accepts plain untrusted text but rejects malformed ownership, oversized and imprecise frames', () => {
  expect(isWorkerOutput(frame)).toBe(true)
  const invalid = [
    { ...frame, leaseId: 'lease-12345678901' },
    { ...frame, sequence: Number.MAX_SAFE_INTEGER + 1 },
    { ...frame, origin: { ...frame.origin, grantId: '' } },
    { ...frame, update: { ...frame.update, text: 'x'.repeat(WORKER_LIMITS.frameBytes + 1) } },
    { ...frame, authority: '/host' },
    { ...frame, update: { kind: 'finished', outcome: { kind: 'exited', code: 256 } } },
  ]
  let checked = 0
  for (const value of invalid) { expect(isWorkerOutput(value)).toBe(false); checked++ }
  expect(checked).toBeGreaterThan(0)
  expect(checked).toBe(invalid.length)
})
it('accepts frame limit evidence only without chunk fields', () => {
  expect(isWorkerOutput({ ...frame, update: { kind: 'frameLimitExceeded' } })).toBe(true)
  expect(isWorkerOutput({ ...frame, update: { kind: 'frameLimitExceeded', text: 'unexpected' } })).toBe(false)
})
it('preserves empty profiles as honest unavailable configuration and refuses duplicates', () => {
  expect(isWorkerProfiles([])).toBe(true)
  const profiles = [{ profileId: 'approved-worker', label: 'Approved worker' }]
  expect(isWorkerProfiles(profiles)).toBe(true)
  expect(profiles).toHaveLength(1)
  expect(isWorkerProfiles([...profiles, ...profiles])).toBe(false)
})
