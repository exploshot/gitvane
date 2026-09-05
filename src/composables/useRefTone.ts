import { REPOSITORY_COPY } from '@/constants/copy'
import { REMOTE_NAME_SEPARATOR } from '@/constants/repositoryView'
import type { RefTone } from '@/constants/repositoryView'
import type { BranchRef } from '@/types/generated/bindings'

export function refTone(branch: BranchRef): RefTone {
  if (branch.kind === 'tag') return 'tag'
  if (branch.kind === 'remoteBranch') return 'remote'
  if (branch.isHead) return 'head'
  return branch.upstream === null ? 'untracked' : 'tracked'
}

export function refLabel(branch: BranchRef): string {
  return branch.isHead ? REPOSITORY_COPY.headRef(branch.name) : branch.name
}

export function remoteNameOf(branch: BranchRef): string | null {
  const [remote] = branch.name.split(REMOTE_NAME_SEPARATOR)
  return remote === undefined || remote.length === 0 ? null : remote
}
