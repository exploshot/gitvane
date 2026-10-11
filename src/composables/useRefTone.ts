import { REPOSITORY_COPY } from '@/constants/copy'
import { branchShortName } from '@/composables/useBranchTargets'
import { GRAPH_REF_ELLIPSIS, GRAPH_REF_LABEL_MAX_LENGTH, GRAPH_REF_LABEL_MIN_PREFIX_LENGTH } from '@/constants/graphWorkspace'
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

export function shortRefLabel(label: string): string {
  if (label.length <= GRAPH_REF_LABEL_MAX_LENGTH) return label
  const lastSegment = label.slice(label.lastIndexOf('/') + 1)
  const suffixLength = Math.max(1, Math.min(lastSegment.length, GRAPH_REF_LABEL_MAX_LENGTH - GRAPH_REF_ELLIPSIS.length - GRAPH_REF_LABEL_MIN_PREFIX_LENGTH))
  const prefixLength = GRAPH_REF_LABEL_MAX_LENGTH - GRAPH_REF_ELLIPSIS.length - suffixLength
  return `${label.slice(0, prefixLength)}${GRAPH_REF_ELLIPSIS}${label.slice(-suffixLength)}`
}

export function remoteNameOf(branch: BranchRef): string | null {
  return branch.kind === 'remoteBranch' && branchShortName(branch) !== null
    ? branch.remoteName : null
}
