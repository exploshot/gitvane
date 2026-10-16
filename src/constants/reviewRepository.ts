import { pluralNoun } from '@/utils/pluralize'
import type { WorkspaceReview } from '@/types/generated/bindings'

export const REVIEW_REPOSITORY_NOT_FOUND = 'not_found'
export const REVIEW_REPOSITORY_NOT_IN_SESSION = 'repository_not_in_session'
export const REVIEW_REPOSITORY_PATH_UNAVAILABLE = 'repository_path_unavailable'

export const REVIEW_REPOSITORY_UNAVAILABLE = 'Link a local repository to save drafts and build a review plan.'
export const REVIEW_REPOSITORY_AUTHORIZATION = 'Access to this repository has not been granted in this session. Reopen it to continue.'
export const reviewRepositoryUnavailableMessageKey = (review: WorkspaceReview): string =>
  `review-repository-unavailable:${JSON.stringify([review.connectionId, review.remoteId, review.number])}`

export const REVIEW_REPOSITORY_LINK_COPY = {
  toastKey: 'review-repository-link',
  invalidSelection: 'Choose a local repository.',
  pickerFailed: 'The repository picker could not be opened.',
  noMatch: 'This local repository does not match the pull request. Choose a matching clone.',
  failed: 'The local repository could not be linked.',
  resolveFailed: 'The local repository for this review could not be resolved.',
} as const

export const REVIEW_REPOSITORY_GRANT_RECOVERY_COPY = {
  toastKey: 'review-repository-grant-recovery',
  message: (count: number): string => `${count} saved repository access ${pluralNoun(count, 'record is', 'records are')} unreadable. The matching local clone was linked.`,
} as const
