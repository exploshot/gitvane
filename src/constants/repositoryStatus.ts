import type { WorkingTreeStatus } from '@/types/generated/bindings'

export const REPOSITORY_STATUS_COPY = {
  heading: 'Working tree',
  idle: 'Open a repository to see its working tree.',
  unavailable: 'Working-tree status is unavailable.',
  clean: 'Working tree clean',
  emptyGroup: 'No changes',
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
  } satisfies Record<WorkingTreeStatus, string>,
  renamedPath: (original: string, current: string) => `${original} → ${current}`,
} as const

export const REPOSITORY_STATUS_GROUPS = ['staged', 'unstaged', 'untracked'] as const
export type RepositoryStatusGroup = typeof REPOSITORY_STATUS_GROUPS[number]
