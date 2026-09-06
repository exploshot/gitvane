import { isRebaseExecution, isRebasePlan } from '@/composables/useRebasePlan'
import { REBASE_RECOVERY_PHASES, REBASE_RECOVERY_UNAVAILABLE_REASONS } from '@/constants/rebase'
import type { RebaseRecovery, RebaseRecoveryUnavailable } from '@/types/generated/bindings'

export function isRebaseRecovery(value: unknown): value is RebaseRecovery {
  if (typeof value !== 'object' || value === null) return false
  const recovery = value as Record<string, unknown>
  if (!isRebasePlan(recovery.plan) || !isRebaseExecution(recovery.execution)
    || recovery.execution.pause === null || typeof recovery.detail !== 'string'
    || typeof recovery.phase !== 'string' || !Object.hasOwn(REBASE_RECOVERY_PHASES, recovery.phase)
    || typeof recovery.canContinue !== 'boolean' || typeof recovery.canAbort !== 'boolean') return false
  if (recovery.phase === 'aborted') return !recovery.canContinue && !recovery.canAbort
  if (recovery.phase === 'publishing') return !recovery.canAbort
  if (recovery.phase === 'applying') return !recovery.canContinue
  return true
}

export function isRebaseRecoveryList(value: unknown): value is RebaseRecovery[] {
  if (!Array.isArray(value) || !value.every(isRebaseRecovery)) return false
  return new Set(value.map(recovery => recovery.execution.pause!.sequencerPath)).size === value.length
}

export function isRebaseRecoveryUnavailable(value: unknown): value is RebaseRecoveryUnavailable {
  if (typeof value !== 'object' || value === null) return false
  const entry = value as Record<string, unknown>
  return typeof entry.registrationPath === 'string' && entry.registrationPath.length > 0
    && typeof entry.sequencerPath === 'string' && typeof entry.detail === 'string'
    && typeof entry.reason === 'string'
    && Object.hasOwn(REBASE_RECOVERY_UNAVAILABLE_REASONS, entry.reason)
}

export function partitionRebaseRecoveryListing(
  value: unknown,
): { available: RebaseRecovery[], unavailable: RebaseRecoveryUnavailable[] } | null {
  if (typeof value !== 'object' || value === null) return null
  const entries = (value as Record<string, unknown>).entries
  if (!Array.isArray(entries)) return null
  const available: RebaseRecovery[] = []
  const unavailable: RebaseRecoveryUnavailable[] = []
  for (const entry of entries) {
    if (typeof entry !== 'object' || entry === null) return null
    const candidate = entry as Record<string, unknown>
    if (candidate.kind === 'available' && isRebaseRecovery(candidate.value)) available.push(candidate.value)
    else if (candidate.kind === 'unavailable' && isRebaseRecoveryUnavailable(candidate.value)) unavailable.push(candidate.value)
    else return null
  }
  if (!isRebaseRecoveryList(available)) return null
  return { available, unavailable }
}
