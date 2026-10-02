import { isRebasePlan } from '@/composables/useRebasePlan'
import { HISTORY_REORDER_COPY } from '@/constants/historyReorder'
import { commands } from '@/types/generated/bindings'
import type { BranchRef, RebasePlan } from '@/types/generated/bindings'

export interface HistoryReorderReady { plan: RebasePlan; shas: ReadonlySet<string> }
export type HistoryReorderPreparation = { ready: HistoryReorderReady; reason: null } | { ready: null; reason: string }

function refused(reason: string): HistoryReorderPreparation { return { ready: null, reason } }

export async function prepareHistoryReorder(repoPath: string, branch: BranchRef | undefined, remotes: readonly BranchRef[]): Promise<HistoryReorderPreparation> {
  if (branch?.kind !== 'localBranch' || branch.upstream === null) return refused(HISTORY_REORDER_COPY.noUpstream)
  if (branch.behind > 0) return refused(HISTORY_REORDER_COPY.behind)
  const upstream = remotes.find(remote => remote.name === branch.upstream || remote.fullName === branch.upstream)
  if (upstream === undefined) return refused(HISTORY_REORDER_COPY.noUpstream)
  const base = await commands.buildRebasePlan(repoPath, upstream.targetSha, branch.targetSha)
  if (base.status === 'error') return refused(base.error.message)
  if (!isRebasePlan(base.data) || base.data.upstreamOid !== upstream.targetSha || base.data.headOid !== branch.targetSha
    || base.data.steps.some(step => step.action !== 'pick' || step.message !== null)
    || new Set(base.data.steps.map(step => step.commitOid)).size !== base.data.steps.length) return refused(HISTORY_REORDER_COPY.invalid)
  if (base.data.steps.length < 2) return refused(HISTORY_REORDER_COPY.noRange)
  const unpublished = new Set(base.data.steps.map(step => step.commitOid))
  const checkedTips = new Set([upstream.targetSha])
  for (const remote of remotes) {
    if (checkedTips.has(remote.targetSha)) continue
    checkedTips.add(remote.targetSha)
    const published = await commands.buildRebasePlan(repoPath, upstream.targetSha, remote.targetSha)
    if (published.status === 'error' || !isRebasePlan(published.data) || published.data.steps.length === 0
      || published.data.upstreamOid !== upstream.targetSha || published.data.headOid !== remote.targetSha) return refused(HISTORY_REORDER_COPY.published)
    if (published.data.steps.some(step => unpublished.has(step.commitOid))) return refused(HISTORY_REORDER_COPY.published)
  }
  return { ready: { plan: base.data, shas: unpublished }, reason: null }
}
