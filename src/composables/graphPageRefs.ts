import type { BranchRef, GraphPageRef } from '@/types/generated/bindings'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'

const REMOTE_REF_PREFIX = 'refs/remotes/'
const TAG_REF_PREFIX = 'refs/tags/'

export function isGraphPageRef(value: unknown): value is GraphPageRef {
  if (typeof value !== 'object' || value === null) return false
  const { fullName, targetSha, isHead } = value as Record<string, unknown>
  return typeof fullName === 'string' && [LOCAL_BRANCH_REF_PREFIX, REMOTE_REF_PREFIX, TAG_REF_PREFIX].some(prefix => fullName.startsWith(prefix) && fullName.length > prefix.length)
    && typeof targetSha === 'string' && /^[a-f0-9]{40}$/i.test(targetSha) && typeof isHead === 'boolean'
    && (!isHead || fullName.startsWith(LOCAL_BRANCH_REF_PREFIX))
}

export function graphPageRefsBySha(refs: readonly GraphPageRef[], metadata: readonly BranchRef[]): Map<string, BranchRef[]> {
  const known = new Map(metadata.map(branch => [branch.fullName, branch]))
  const grouped = new Map<string, BranchRef[]>()
  for (const ref of refs) {
    const fullName = ref.fullName
    const local = fullName.startsWith(LOCAL_BRANCH_REF_PREFIX)
    const remote = fullName.startsWith(REMOTE_REF_PREFIX)
    const name = fullName.slice((local ? LOCAL_BRANCH_REF_PREFIX : remote ? REMOTE_REF_PREFIX : TAG_REF_PREFIX).length)
    const remoteName = remote ? name.split('/')[0] ?? null : null
    const previous = known.get(fullName)
    const branch: BranchRef = {
      name,
      fullName,
      kind: local ? 'localBranch' : remote ? 'remoteBranch' : 'tag',
      remoteName,
      targetSha: ref.targetSha,
      isHead: ref.isHead,
      upstream: previous?.upstream ?? null,
      ahead: previous?.ahead ?? 0,
      behind: previous?.behind ?? 0,
    }
    const atSha = grouped.get(ref.targetSha)
    if (atSha === undefined) grouped.set(ref.targetSha, [branch])
    else atSha.push(branch)
  }
  return grouped
}
