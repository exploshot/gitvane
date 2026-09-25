import type { RebasePlan } from '@/types/generated/bindings'

export interface HistoryReorderDrop { sourceSha: string; targetSha: string; before: boolean }

export function reorderedHistoryPlan(plan: RebasePlan, drop: HistoryReorderDrop): RebasePlan | null {
  const source = plan.steps.findIndex(step => step.commitOid === drop.sourceSha)
  const target = plan.steps.findIndex(step => step.commitOid === drop.targetSha)
  if (source < 0 || target < 0 || source === target) return null
  const steps = plan.steps.map(step => ({ ...step }))
  const [moved] = steps.splice(source, 1)
  if (moved === undefined) return null
  const destination = steps.findIndex(step => step.commitOid === drop.targetSha)
  if (destination < 0) return null
  steps.splice(destination + (drop.before ? 1 : 0), 0, moved)
  if (steps.every((step, index) => step.commitOid === plan.steps[index]?.commitOid)) return null
  return { ...plan, steps }
}
