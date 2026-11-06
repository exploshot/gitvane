import { REPOSITORY_COMPLETION_COPY as copy } from '@/constants/repositoryCommands'
import { shortOid } from '@/constants/oid'
import type { BranchRef, FetchOutcome, PushOutcome } from '@/types/generated/bindings'

type TrackedBranch = Pick<BranchRef, 'name' | 'ahead' | 'behind'>

function deltaText(branch: TrackedBranch | undefined): string | null {
  if (branch === undefined) return null
  const parts: string[] = []
  if (branch.ahead > 0) parts.push(copy.ahead(branch.ahead))
  if (branch.behind > 0) parts.push(copy.behind(branch.behind))
  return parts.length === 0 ? null : parts.join(copy.deltaSeparator)
}

export function fetchCompletionText(outcome: FetchOutcome, branch: TrackedBranch | undefined): string {
  const delta = deltaText(branch)
  if (delta !== null && branch !== undefined) return copy.fetched(outcome.remoteName, `${branch.name} ${delta}`)
  return copy.fetched(outcome.remoteName,
    outcome.updates.length === 0 ? copy.noChanges : copy.updatedRefs(outcome.updates.length))
}

export function pushCompletionText(outcome: PushOutcome, branch: TrackedBranch | undefined): string {
  return copy.pushed(outcome.branchName, outcome.remoteName, deltaText(branch))
}

export function commitCompletionText(commitOid: string, amend: boolean, branch: TrackedBranch | undefined): string {
  const render = amend ? copy.amended : copy.committed
  return render(shortOid(commitOid), branch?.name ?? null)
}
