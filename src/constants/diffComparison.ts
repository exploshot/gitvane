import { shortOid } from '@/constants/oid'
import type { DiffTarget } from '@/types/generated/bindings'

export const DIFF_COMPARISON_COPY = {
  before: 'Before',
  after: 'After',
  index: 'Index',
  workingTree: 'Working tree',
  head: 'HEAD',
  emptyTree: 'Empty tree',
} as const

interface RevisionLabel {
  text: string
  title: string
  oid: string | null
}

interface ComparisonLabels {
  before: RevisionLabel
  after: RevisionLabel
}

function namedRevision(text: string): RevisionLabel {
  return { text, title: text, oid: null }
}

function commitRevision(sha: string): RevisionLabel {
  return { text: shortOid(sha), title: sha, oid: sha }
}

export function diffComparisonLabels(target: DiffTarget | null): ComparisonLabels | null {
  if (target === null) return null
  switch (target.kind) {
    case 'workdirToIndex':
      return { before: namedRevision(DIFF_COMPARISON_COPY.index), after: namedRevision(DIFF_COMPARISON_COPY.workingTree) }
    case 'indexToHead':
      return { before: namedRevision(DIFF_COMPARISON_COPY.head), after: namedRevision(DIFF_COMPARISON_COPY.index) }
    case 'treeToTree':
      return { before: commitRevision(target.oldSha), after: commitRevision(target.newSha) }
    case 'emptyTreeToTree':
      return { before: namedRevision(DIFF_COMPARISON_COPY.emptyTree), after: commitRevision(target.newSha) }
    case 'treeToWorkdir':
      return { before: commitRevision(target.sha), after: namedRevision(DIFF_COMPARISON_COPY.workingTree) }
  }
}
