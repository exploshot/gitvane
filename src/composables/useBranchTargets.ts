import type { BranchRef } from '@/types/generated/bindings'

const REMOTE_HEAD_SEGMENT = 'HEAD'
const LOCAL_REF_PREFIX = 'refs/heads/'

function trackedBranchSegment(name: string): string | null {
  const separator = name.indexOf('/')
  if (separator < 1) return null
  const branch = name.slice(separator + 1)
  if (branch.length === 0 || branch === REMOTE_HEAD_SEGMENT) return null
  return branch
}

export function localBranchNameOf(branch: BranchRef): string | null {
  if (branch.kind === 'localBranch') return branch.name
  if (branch.kind !== 'remoteBranch') return null
  return trackedBranchSegment(branch.name)
}

export function localFullNameOf(branch: BranchRef): string | null {
  const name = localBranchNameOf(branch)
  return name === null ? null : `${LOCAL_REF_PREFIX}${name}`
}
