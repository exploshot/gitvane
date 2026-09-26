import type { RemoteBranchReviewUnavailableReason } from '@/types/generated/bindings'

export const REMOTE_BRANCH_REVIEW_UNAVAILABLE_COPY: Record<RemoteBranchReviewUnavailableReason, string> = {
  invalidRemoteReference: 'The selected reference is not a remote branch.',
  missingSelectedRemote: 'The selected remote is no longer configured.',
  staleExpectedOid: 'The selected remote branch changed. Open the menu again.',
  unrecognizedSelectedRemote: 'The selected remote is not connected to a provider.',
  disconnectedAccount: 'The provider account is disconnected.',
  providerRepositoryNotCached: 'The provider repository is not available.',
  repositoryNotLinked: 'This repository is not linked to the selected provider remote.',
  ambiguousProviderRepository: 'The selected provider repository is ambiguous.',
  noMatchingOpenPullRequest: 'No open pull request matches this remote branch.',
  ambiguousMatchingPullRequests: 'More than one pull request matches this remote branch.',
  forkPullRequest: 'Fork pull requests are not available from this menu.',
  invalidInventoryCursor: 'The provider returned an invalid pull request inventory.',
  repeatedInventoryCursor: 'The provider returned a repeated pull request inventory page.',
  inventoryTruncated: 'The provider pull request inventory is incomplete.',
}

export const REMOTE_BRANCH_REVIEW_COPY = {
  resolveFailed: 'Unable to resolve this pull request.',
  connectionUnavailable: 'The provider connection is no longer available.',
} as const
