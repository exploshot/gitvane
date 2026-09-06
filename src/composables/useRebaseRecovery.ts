import { isRebaseExecution, isRebasePlan } from '@/composables/useRebasePlan'
import { REBASE_RECOVERY_PHASES } from '@/constants/rebase'
import type { RebaseRecovery } from '@/types/generated/bindings'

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
