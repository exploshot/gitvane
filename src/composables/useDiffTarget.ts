import { FIRST_PARENT_INDEX } from '@/constants/repositoryView'
import type { CommitNode, DiffTarget } from '@/types/generated/bindings'

export function commitDiffTarget(commit: CommitNode): DiffTarget {
  const parent = commit.parents[FIRST_PARENT_INDEX]
  return parent === undefined
    ? { kind: 'emptyTreeToTree', newSha: commit.sha }
    : { kind: 'treeToTree', oldSha: parent, newSha: commit.sha }
}

export function isWorkingDiffTarget(target: DiffTarget): boolean {
  return target.kind === 'workdirToIndex' || target.kind === 'indexToHead'
}

export function sameDiffTarget(left: DiffTarget, right: DiffTarget): boolean {
  if (left.kind === 'treeToTree') return right.kind === left.kind && left.oldSha === right.oldSha && left.newSha === right.newSha
  if (left.kind === 'emptyTreeToTree') return right.kind === left.kind && left.newSha === right.newSha
  return left.kind === right.kind
}
