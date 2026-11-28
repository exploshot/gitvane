import type { StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

export function isConflictedEntry(entry: StatusEntry): boolean {
  const { indexStatus, worktreeStatus } = entry
  return indexStatus === 'conflicted' || worktreeStatus === 'conflicted'
    || (indexStatus === 'added' && worktreeStatus === 'added')
    || (indexStatus === 'deleted' && worktreeStatus === 'deleted')
}

export const REPOSITORY_STATUS_COPY = {
  heading: 'Working tree',
  idle: 'Open a repository to see its working tree.',
  unavailable: 'Working-tree status is unavailable.',
  clean: 'Working tree clean',
  groups: {
    staged: 'Staged',
    unstaged: 'Unstaged',
    untracked: 'Untracked',
  },
  statuses: {
    unmodified: 'Unmodified',
    modified: 'Modified',
    added: 'Added',
    deleted: 'Deleted',
    renamed: 'Renamed',
    copied: 'Copied',
    untracked: 'Untracked',
    ignored: 'Ignored',
    conflicted: 'Conflicted',
    typeChanged: 'Type changed',
  } satisfies Record<WorkingTreeStatus, string>,
  renamedPath: (original: string, current: string) => `${original} → ${current}`,
} as const

export const STATUS_CODE_LETTERS = {
  unmodified: '·',
  modified: 'M',
  added: 'A',
  deleted: 'D',
  renamed: 'R',
  copied: 'C',
  untracked: 'U',
  ignored: 'I',
  conflicted: '!',
  typeChanged: 'T',
} as const satisfies Record<WorkingTreeStatus, string>

export const STATUS_CODE_TONES = {
  unmodified: 'text-tx3',
  modified: 'text-amber',
  added: 'text-green',
  deleted: 'text-red',
  renamed: 'text-blue',
  copied: 'text-ac2',
  untracked: 'text-teal',
  ignored: 'text-tx3',
  conflicted: 'text-red',
  typeChanged: 'text-amber',
} as const satisfies Record<WorkingTreeStatus, string>

export const REPOSITORY_STATUS_GROUPS = ['staged', 'unstaged', 'untracked'] as const
export type RepositoryStatusGroup = typeof REPOSITORY_STATUS_GROUPS[number]
