import type { IpcError, RemoteWorkerLaunch, RemoteWorkerOutputEvent, RemoteWorkerProfile, RemoteWorkerSubscription } from '../src/types/generated/bindings'

const LIMIT = 64
export const WORKER_FIXTURE_ORIGIN = { endpoint: 'remote://qa-worker-repository', sessionId: 'qa-session-1234567', incarnation: 'qa-incarnation-12345', grantId: 'qa-grant-123456789' }
export const WORKER_FIXTURE_PROFILE = 'qa-worker'
let nextId = 0
let subscription: { id: number; delivered: number; acknowledged: number; send: (frame: RemoteWorkerOutputEvent) => void } | null = null
function invalid(): never { throw { code: 'validation', message: 'Invalid QA worker request' } satisfies IpcError }
export function resetWorkerFixture(): void { subscription = null }
export function workerProfiles(): RemoteWorkerProfile[] { return [{ profileId: WORKER_FIXTURE_PROFILE, label: 'QA worker' }] }
export function subscribeWorker(args?: Record<string, unknown>): RemoteWorkerSubscription {
  const output = args?.output
  if (subscription !== null || typeof output !== 'object' || output === null || !('onmessage' in output) || typeof output.onmessage !== 'function') return invalid()
  const receive = output.onmessage.bind(output) as (frame: RemoteWorkerOutputEvent) => void
  subscription = { id: ++nextId, delivered: 0, acknowledged: 0, send: receive }
  return { id: subscription.id, unacknowledgedLimit: LIMIT }
}
export function acknowledgeWorker(args?: Record<string, unknown>): null {
  if (subscription === null || args?.subscription !== subscription.id || typeof args.delivered !== 'number'
    || !Number.isSafeInteger(args.delivered) || args.delivered < subscription.acknowledged || args.delivered > subscription.delivered) return invalid()
  subscription.acknowledged = args.delivered
  return null
}
export function launchWorker(args?: Record<string, unknown>): RemoteWorkerLaunch {
  if (subscription === null || args?.repoPath !== WORKER_FIXTURE_ORIGIN.endpoint || args.profileId !== WORKER_FIXTURE_PROFILE
    || typeof args.taskId !== 'string' || !args.taskId || typeof args.input !== 'string' || !args.input.trim()) return invalid()
  return { origin: WORKER_FIXTURE_ORIGIN, profileId: WORKER_FIXTURE_PROFILE, taskId: args.taskId, leaseId: '0123456789abcdef0123456789abcdef' }
}
export function deliverWorkerFixture(frame: RemoteWorkerOutputEvent): void {
  if (subscription === null || subscription.delivered - subscription.acknowledged >= LIMIT) return invalid()
  subscription.delivered++
  subscription.send(structuredClone(frame))
}
