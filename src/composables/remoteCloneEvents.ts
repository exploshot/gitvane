import { CLONE_FAILURES, CLONE_STAGES } from '@/constants/remoteClone'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import type { CloneFailure, CloneProgressFrame, CloneStage, LocalCloneProgressEvent } from '@/types/generated/bindings'

// see NGG-285/remote_protocol.rs:9-11: opaque identifiers are 16-128 bytes
// of [A-Za-z0-9_-]; a request-id sequence is a positive decimal with no
// leading zero and at most 20 digits.
const IDENTIFIER = /^[A-Za-z0-9_-]{16,128}$/
const SEQUENCE = /^[1-9][0-9]{0,19}$/
const HEX_OID = /^([0-9a-f]{40}|[0-9a-f]{64})$/

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function keys(value: Record<string, unknown>, expected: string[]): boolean {
  return Object.keys(value).length === expected.length && expected.every(key => Object.hasOwn(value, key))
}

function isNonNegativeInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0
}

function isCloneProgressUpdateFrame(value: unknown): boolean {
  if (!record(value) || !keys(value, ['stage', 'completedUnits', 'totalUnits'])) return false
  if (typeof value.stage !== 'string' || !CLONE_STAGES.includes(value.stage as CloneStage)) return false
  if (!isNonNegativeInteger(value.completedUnits)) return false
  if (value.totalUnits === null) return true
  return isNonNegativeInteger(value.totalUnits) && value.totalUnits >= value.completedUnits
}

function isCloneCompletionFrame(value: unknown): boolean {
  if (!record(value) || typeof value.type !== 'string') return false
  if (value.type === 'cancelled') return keys(value, ['type'])
  if (value.type === 'succeeded') {
    return keys(value, ['type', 'headOid', 'destination']) && typeof value.destination === 'string'
      && (value.headOid === null || (typeof value.headOid === 'string' && HEX_OID.test(value.headOid)))
  }
  if (value.type === 'failed') {
    return keys(value, ['type', 'failure', 'detail'])
      && typeof value.failure === 'string' && CLONE_FAILURES.includes(value.failure as CloneFailure)
      && (value.detail === null || typeof value.detail === 'string')
  }
  return false
}

function isCloneJobUpdateFrame(value: unknown): boolean {
  if (!record(value) || typeof value.kind !== 'string' || !keys(value, ['kind', 'value'])) return false
  if (value.kind === 'progress') return isCloneProgressUpdateFrame(value.value)
  if (value.kind === 'finished') return isCloneCompletionFrame(value.value)
  return false
}

export function isCloneProgressFrame(value: unknown): value is CloneProgressFrame {
  if (!record(value)
    || !keys(value, ['jsonrpc', 'protocolVersion', 'method', 'sessionId', 'incarnation', 'jobId', 'sequence', 'update'])) {
    return false
  }
  if (value.jsonrpc !== '2.0' || value.protocolVersion !== REMOTE_PROTOCOL_VERSION || value.method !== 'clone.progress') {
    return false
  }
  if (typeof value.sessionId !== 'string' || !IDENTIFIER.test(value.sessionId)) return false
  if (typeof value.incarnation !== 'string' || !IDENTIFIER.test(value.incarnation)) return false
  if (typeof value.jobId !== 'string' || !IDENTIFIER.test(value.jobId)) return false
  if (typeof value.sequence !== 'string' || !SEQUENCE.test(value.sequence)) return false
  return isCloneJobUpdateFrame(value.update)
}

// see NGG-346: local_clone.rs emits no session/incarnation/sequence - the
// window's own listener lifecycle, not a session, bounds a local clone job.
export function isLocalCloneProgressEvent(value: unknown): value is LocalCloneProgressEvent {
  if (!record(value) || !keys(value, ['jobId', 'update'])) return false
  if (typeof value.jobId !== 'string' || !IDENTIFIER.test(value.jobId)) return false
  return isCloneJobUpdateFrame(value.update)
}
