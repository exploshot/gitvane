import { isRebaseExecution } from '@/composables/useRebasePlan'
import { PULL_REFUSAL_COPY, PULL_STATUS_COPY } from '@/constants/repositoryCommands'
import type { PullOutcome } from '@/types/generated/bindings'

const nullableText = (value: unknown): value is string | null => value === null || typeof value === 'string' && value.length > 0
const nullableOid = (value: unknown): value is string | null => value === null || typeof value === 'string' && /^[a-f0-9]{40}$/i.test(value)

export function isPullOutcome(value: unknown): value is PullOutcome {
  if (typeof value !== 'object' || value === null) return false
  const outcome = value as Record<string, unknown>
  if (!nullableText(outcome.branchName) || !nullableText(outcome.remoteName) || !nullableText(outcome.upstreamRef)
    || !nullableOid(outcome.previousOid) || !nullableOid(outcome.targetOid) || !nullableOid(outcome.headOid)
    || typeof outcome.status !== 'string' || !Object.hasOwn(PULL_STATUS_COPY, outcome.status)
    || !(outcome.refusalReason === null || typeof outcome.refusalReason === 'string' && Object.hasOwn(PULL_REFUSAL_COPY, outcome.refusalReason))) return false
  if (outcome.status === 'refused') return outcome.refusalReason !== null && outcome.rebase === null
  if (outcome.refusalReason !== null) return false
  if (outcome.status === 'paused' || outcome.status === 'rebased') {
    return isRebaseExecution(outcome.rebase) && outcome.previousOid !== null && outcome.targetOid !== null
      && (outcome.status === 'paused' ? outcome.rebase.pause !== null : outcome.rebase.pause === null)
  }
  return outcome.rebase === null && (outcome.status === 'cancelled' || outcome.previousOid !== null && outcome.targetOid !== null)
}
