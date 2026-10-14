import { REPOSITORY_LOSS_ERROR_CODES, REPOSITORY_SESSION_ERROR_CODE, WORKTREE_MISSING_ERROR_CODES } from '@/constants/repositoryRefresh'

export const REPOSITORY_UNAVAILABLE_REASONS = ['repository', 'path', 'worktree', 'loadFailure'] as const
export type RepositoryUnavailableReason = typeof REPOSITORY_UNAVAILABLE_REASONS[number]

export function isRepositoryPathUnavailableCode(code: string): boolean {
  return REPOSITORY_LOSS_ERROR_CODES.has(code) || WORKTREE_MISSING_ERROR_CODES.has(code)
}

export function isRepositoryScopeUnavailableCode(code: string): boolean {
  return isRepositoryPathUnavailableCode(code) || code === REPOSITORY_SESSION_ERROR_CODE
}

export const REPOSITORY_UNAVAILABLE_COPY = {
  repository: {
    title: 'Repository unavailable',
    recovery: 'Reopen the repository or choose another repository.',
  },
  path: {
    title: 'Path unavailable',
    recovery: 'Choose another path or refresh the repository view.',
  },
  worktree: {
    title: 'Worktree unavailable',
    recovery: 'Refresh the worktree list or reopen the repository.',
  },
  loadFailure: {
    title: 'Unable to load',
    recovery: 'Retry loading the repository or stack.',
  },
} as const satisfies Record<RepositoryUnavailableReason, { title: string; recovery: string }>
