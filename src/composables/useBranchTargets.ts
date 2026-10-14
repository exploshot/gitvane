import type { BranchRef } from '@/types/generated/bindings'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'

const REMOTE_HEAD_SEGMENT = 'HEAD'

export function branchShortName(branch: BranchRef): string | null {
  if (branch.kind === 'localBranch') return branch.name
  if (branch.kind !== 'remoteBranch' || typeof branch.remoteName !== 'string' || branch.remoteName.length === 0) return null
  const prefix = `${branch.remoteName}/`
  if (!branch.name.startsWith(prefix)) return null
  const shortName = branch.name.slice(prefix.length)
  return shortName.length > 0 ? shortName : null
}

export function localBranchNameOf(branch: BranchRef): string | null {
  const name = branchShortName(branch)
  return name === null || name.length === 0 || (branch.kind === 'remoteBranch' && name === REMOTE_HEAD_SEGMENT) ? null : name
}

export function localFullNameOf(branch: BranchRef): string | null {
  const name = localBranchNameOf(branch)
  return name === null ? null : `${LOCAL_BRANCH_REF_PREFIX}${name}`
}
