import { WORKER_LIMITS } from '@/constants/remoteWorkers'
import type { RemoteWorkerLaunch, RemoteWorkerOrigin, RemoteWorkerOutputEvent, RemoteWorkerProfile } from '@/types/generated/bindings'

const ID = /^[A-Za-z0-9_-]{16,128}$/
const LEASE_ID = /^[0-9a-f]{32}$/
const PROFILE = /^[a-z0-9][a-z0-9-]{0,63}$/
export function workerBytes(value: string): number { return new TextEncoder().encode(value).length }
function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
function keys(value: Record<string, unknown>, names: string[]): boolean {
  return Object.keys(value).length === names.length && names.every(name => Object.hasOwn(value, name))
}
function integer(value: unknown): value is number { return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 }
export function isWorkerOrigin(value: unknown): value is RemoteWorkerOrigin {
  return record(value) && keys(value, ['endpoint', 'sessionId', 'incarnation', 'grantId'])
    && typeof value.endpoint === 'string' && value.endpoint.length > 0 && workerBytes(value.endpoint) <= WORKER_LIMITS.endpointBytes
    && [value.sessionId, value.incarnation, value.grantId].every(id => typeof id === 'string' && ID.test(id))
}
export function sameWorkerOrigin(left: RemoteWorkerOrigin, right: RemoteWorkerOrigin): boolean {
  return left.endpoint === right.endpoint && left.sessionId === right.sessionId
    && left.incarnation === right.incarnation && left.grantId === right.grantId
}
export function isWorkerProfiles(value: unknown): value is RemoteWorkerProfile[] {
  return Array.isArray(value) && value.length <= WORKER_LIMITS.profiles
    && value.every(profile => record(profile) && keys(profile, ['profileId', 'label'])
      && typeof profile.profileId === 'string' && PROFILE.test(profile.profileId)
      && typeof profile.label === 'string' && profile.label.trim().length > 0
      && workerBytes(profile.label) <= WORKER_LIMITS.labelBytes && ![...profile.label].some(character => character.charCodeAt(0) < 32 || (character.charCodeAt(0) >= 127 && character.charCodeAt(0) <= 159)))
    && new Set(value.map(profile => profile.profileId)).size === value.length
}
export function isWorkerLaunch(value: unknown): value is RemoteWorkerLaunch {
  return record(value) && keys(value, ['origin', 'profileId', 'taskId', 'leaseId']) && isWorkerOrigin(value.origin)
    && typeof value.profileId === 'string' && PROFILE.test(value.profileId)
    && typeof value.taskId === 'string' && ID.test(value.taskId)
    && typeof value.leaseId === 'string' && LEASE_ID.test(value.leaseId)
}
export function isWorkerOutput(value: unknown): value is RemoteWorkerOutputEvent {
  if (!record(value) || !keys(value, ['origin', 'leaseId', 'sequence', 'update']) || !isWorkerOrigin(value.origin)
    || typeof value.leaseId !== 'string' || !LEASE_ID.test(value.leaseId) || !integer(value.sequence) || value.sequence === 0
    || !record(value.update)) return false
  const update = value.update
  if (update.kind === 'chunk') return keys(update, ['kind', 'stream', 'text'])
    && (update.stream === 'stdout' || update.stream === 'stderr') && typeof update.text === 'string'
    && update.text.length > 0 && workerBytes(update.text) <= WORKER_LIMITS.frameBytes
  if (update.kind === 'truncated') return keys(update, ['kind', 'droppedBytes']) && integer(update.droppedBytes) && update.droppedBytes > 0
  if (update.kind !== 'finished' || !keys(update, ['kind', 'outcome']) || !record(update.outcome)) return false
  const outcome = update.outcome
  if (outcome.kind === 'exited') return keys(outcome, ['kind', 'code']) && integer(outcome.code) && outcome.code <= 255
  if (outcome.kind === 'signaled') return keys(outcome, ['kind', 'signal']) && integer(outcome.signal) && outcome.signal > 0 && outcome.signal <= 64
  return (outcome.kind === 'fenced' || outcome.kind === 'launchFailed') && keys(outcome, ['kind'])
}
