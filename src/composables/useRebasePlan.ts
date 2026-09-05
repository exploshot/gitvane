import { REBASE_ACTIONS } from '@/constants/rebase'
import type { RebaseAction, RebaseExecution, RebasePause, RebasePlan } from '@/types/generated/bindings'

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

export function isRebaseAction(value: unknown): value is RebaseAction {
  return REBASE_ACTIONS.some((action) => action === value)
}

export function isRebasePlan(value: unknown): value is RebasePlan {
  return record(value) && typeof value.upstreamOid === 'string' &&
    typeof value.headOid === 'string' && Array.isArray(value.steps) &&
    value.steps.every((step: unknown) => record(step) && isRebaseAction(step.action) &&
      typeof step.commitOid === 'string' && (step.message === null || typeof step.message === 'string'))
}

function isRebasePause(value: unknown): value is RebasePause {
  return record(value) && typeof value.sequencerPath === 'string' &&
    typeof value.editCommitOid === 'string' && typeof value.nextStepIndex === 'number' &&
    Number.isSafeInteger(value.nextStepIndex) && value.nextStepIndex >= 0
}

export function isRebaseExecution(value: unknown): value is RebaseExecution {
  return record(value) && typeof value.sequencerHeadOid === 'string' &&
    typeof value.appliedStepCount === 'number' && Number.isSafeInteger(value.appliedStepCount) &&
    value.appliedStepCount >= 0 && (value.pause === null || isRebasePause(value.pause))
}

export function rebaseGroups(plan: RebasePlan): (string | null)[] {
  let parent: string | null = null
  return plan.steps.map((step) => {
    if (step.action === 'squash' || step.action === 'fixup') return parent
    if (step.action !== 'drop') parent = step.commitOid
    return null
  })
}
