import { isRecord as record } from '@/composables/validation'
import {
  isRemoteProtocolText, isRemoteRepositoryPath, REMOTE_LOSS_LIMIT_COPY, REMOTE_LOSS_SIDE_COPY,
} from '@/constants/remoteConnect'
import type { RemoteRepositoryEvent } from '@/types/generated/bindings'

export const REMOTE_EVENT_NAME = 'remote-repository-event'
export type RemoteAvailabilityStatus = 'connected' | 'invalidated' | 'reconnecting' | 'disconnected'

export function remoteInvalidationAllowed(status: RemoteAvailabilityStatus): boolean {
  return status === 'connected' || status === 'invalidated'
}

export const REMOTE_REFRESH_COPY = {
  disconnected: 'Remote repository connection closed.',
  unavailable: 'Remote repository notifications unavailable.',
} as const
const MAX_U64 = 18446744073709551615n
const MAX_U32 = 4294967295
const IDENTIFIER = /^[A-Za-z0-9_-]{16,128}$/
const DECIMAL = /^[1-9][0-9]{0,19}$/
const REMOTE_REPOSITORY_COUNT = 1
export function isRemoteRepository(path: string | null): boolean {
  return path !== null && /^remote:\/\//i.test(path)
}
function keys(value: Record<string, unknown>, expected: string[]): boolean {
  return Object.keys(value).length === expected.length && expected.every(key => Object.hasOwn(value, key))
}
function counter(value: unknown): value is string {
  return typeof value === 'string' && DECIMAL.test(value) && BigInt(value) <= MAX_U64
}
function stagingJob(value: unknown): boolean {
  return record(value) && keys(value, ['queryKey', 'sequence']) && typeof value.queryKey === 'string'
    && value.queryKey.length > 0
    && typeof value.sequence === 'number' && Number.isInteger(value.sequence) && value.sequence >= 0 && value.sequence <= MAX_U32
}
function catalog(value: unknown): boolean {
  if (!record(value) || !keys(value, ['schemaVersion', 'sessionId', 'incarnation', 'daemonVersion', 'repositories', 'resourceBundleStatus', 'resourceStagingJob'])
    || !stagingJob(value.resourceStagingJob)
    || value.schemaVersion !== 1 || typeof value.sessionId !== 'string' || !IDENTIFIER.test(value.sessionId)
    || typeof value.incarnation !== 'string' || !IDENTIFIER.test(value.incarnation)
    || typeof value.daemonVersion !== 'string' || !isRemoteProtocolText(value.daemonVersion)
    || (value.resourceBundleStatus !== 'unknown' && value.resourceBundleStatus !== 'missing'
      && value.resourceBundleStatus !== 'failedVerification' && value.resourceBundleStatus !== 'available')
    || !Array.isArray(value.repositories) || value.repositories.length !== REMOTE_REPOSITORY_COUNT) return false
  const binding: unknown = value.repositories[0]
  if (!record(binding) || !keys(binding, ['endpoint', 'grantId', 'label', 'repositoryPath'])
    || typeof binding.grantId !== 'string' || !IDENTIFIER.test(binding.grantId)
    || typeof binding.label !== 'string' || !isRemoteProtocolText(binding.label)
    || typeof binding.repositoryPath !== 'string' || !isRemoteRepositoryPath(binding.repositoryPath)
    || typeof binding.endpoint !== 'string') return false
  return binding.endpoint === `remote://${value.sessionId.length}-${value.sessionId}-${value.incarnation}/${binding.grantId}`
}
function lossTail(value: unknown): boolean {
  return value === null || (record(value) && keys(value, ['text', 'truncated'])
    && typeof value.text === 'string' && typeof value.truncated === 'boolean')
}
function lossCause(value: unknown): boolean {
  return record(value) && keys(value, ['side', 'limit', 'exitCode', 'tunnelStderr', 'launcherStderr'])
    && typeof value.side === 'string' && Object.hasOwn(REMOTE_LOSS_SIDE_COPY, value.side)
    && (value.limit === null || (typeof value.limit === 'string' && Object.hasOwn(REMOTE_LOSS_LIMIT_COPY, value.limit)))
    && (value.exitCode === null || Number.isInteger(value.exitCode))
    && lossTail(value.tunnelStderr) && lossTail(value.launcherStderr)
}
export function isRemoteRepositoryEvent(value: unknown): value is RemoteRepositoryEvent {
  if (!record(value) || !keys(value, ['schemaVersion', 'endpoint', 'sessionId', 'incarnation', 'event'])
    || value.schemaVersion !== 1 || typeof value.endpoint !== 'string'
    || typeof value.sessionId !== 'string' || !IDENTIFIER.test(value.sessionId)
    || typeof value.incarnation !== 'string' || !IDENTIFIER.test(value.incarnation)) return false
  const prefix = `remote://${value.sessionId.length}-${value.sessionId}-${value.incarnation}/`
  if (!value.endpoint.startsWith(prefix) || !IDENTIFIER.test(value.endpoint.slice(prefix.length))) return false
  const event = value.event
  if (!record(event)) return false
  if (event.type === 'disconnected') {
    return keys(event, ['type', 'reason', 'cause']) && (event.reason === 'requested' || event.reason === 'transportLost')
      && (event.cause === null || lossCause(event.cause))
  }
  if (event.type === 'reconnecting') return keys(event, ['type'])
  if (event.type === 'stagingJobRegistered') return keys(event, ['type', 'job']) && stagingJob(event.job)
  if (event.type === 'reconnected') return keys(event, ['type', 'catalog']) && catalog(event.catalog)
  return event.type === 'invalidated' && keys(event, ['type', 'epoch', 'sequence', 'generation', 'kind'])
    && counter(event.epoch) && counter(event.sequence) && counter(event.generation)
    && (event.kind === 'changed' || event.kind === 'resyncRequired')
}
