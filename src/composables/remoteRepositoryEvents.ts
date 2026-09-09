import type { RemoteRepositoryEvent } from '@/types/generated/bindings'

export const REMOTE_EVENT_NAME = 'remote-repository-event'
export const REMOTE_REFRESH_COPY = {
  disconnected: 'Remote repository connection closed.',
  unavailable: 'Remote repository notifications unavailable.',
} as const
const MAX_U64 = 18446744073709551615n
const IDENTIFIER = /^[A-Za-z0-9_-]{16,128}$/
const DECIMAL = /^[1-9][0-9]{0,19}$/
export function isRemoteRepository(path: string | null): boolean {
  return path !== null && /^remote:\/\//i.test(path)
}
function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
function keys(value: Record<string, unknown>, expected: string[]): boolean {
  return Object.keys(value).length === expected.length && expected.every(key => Object.hasOwn(value, key))
}
function counter(value: unknown): value is string {
  return typeof value === 'string' && DECIMAL.test(value) && BigInt(value) <= MAX_U64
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
    return keys(event, ['type', 'reason']) && (event.reason === 'requested' || event.reason === 'transportLost')
  }
  return event.type === 'invalidated' && keys(event, ['type', 'epoch', 'sequence', 'generation', 'kind'])
    && counter(event.epoch) && counter(event.sequence) && counter(event.generation)
    && (event.kind === 'changed' || event.kind === 'resyncRequired')
}
