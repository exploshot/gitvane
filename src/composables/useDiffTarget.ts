import { FIRST_PARENT_INDEX } from '@/constants/repositoryView'
import type { WorkingListScope } from '@/constants/repositoryWorkbench'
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

export function diffTargetKey(target: DiffTarget): string {
  switch (target.kind) {
    case 'treeToTree': return JSON.stringify([target.kind, target.oldSha, target.newSha])
    case 'emptyTreeToTree': return JSON.stringify([target.kind, target.newSha])
    case 'treeToWorkdir': return JSON.stringify([target.kind, target.sha])
    case 'workdirToIndex':
    case 'indexToHead': return JSON.stringify([target.kind])
  }
}

export function workingListScope(repoPath: string, target: DiffTarget): WorkingListScope {
  return { repoPath, target: diffTargetKey(target) }
}

export function sameDiffTarget(left: DiffTarget, right: DiffTarget): boolean {
  if (left.kind === 'treeToTree') return right.kind === left.kind && left.oldSha === right.oldSha && left.newSha === right.newSha
  if (left.kind === 'emptyTreeToTree') return right.kind === left.kind && left.newSha === right.newSha
  return left.kind === right.kind
}
