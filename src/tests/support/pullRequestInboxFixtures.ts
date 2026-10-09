import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import type { PrInboxAccountStatus, PrInboxBucket, PrInboxPage, PrInboxRow } from '@/types/generated/bindings'

export function inboxRow(number: number, overrides: Partial<Omit<PrInboxRow, 'pullRequest'>> = {}, title = `Change ${number}`): PrInboxRow {
  return {
    pullRequest: {
      id: `pull-request-${number}`, providerRepositoryId: 'provider-repository-1', remotePullRequestId: `remote-${number}`,
      number, title, state: 'open', headOid: 'a'.repeat(40), fetchedAt: 1_700_000_000, baseOid: null,
      author: 'ada', labels: null, reviewDecision: null, providerUpdatedAt: null,
      display: PR_DISPLAY_UNAVAILABLE,
    },
    isDraft: false,
    ciStatus: null,
    additions: null,
    deletions: null,
    changesCount: null,
    changeSizeTooLarge: false,
    connectionId: 'github|account-1',
    providerAccountId: 'provider_account:1',
    providerKind: 'gitHub',
    providerHost: 'github.com',
    repositoryRemoteId: 'remote-repository-1',
    repositoryFullPath: 'acme/widgets',
    ...overrides,
  }
}

export function inboxPage(bucket: PrInboxBucket, items: PrInboxRow[], accounts: PrInboxAccountStatus[] = []): PrInboxPage {
  return {
    bucket, items, accounts, truncated: false,
    authoredCount: bucket === 'authored' ? items.length : 0,
    reviewRequestedCount: bucket === 'reviewRequested' ? items.length : 0,
    allCount: items.length,
  }
}

export function inboxAccountStatus(overrides: Partial<PrInboxAccountStatus> = {}): PrInboxAccountStatus {
  return {
    connectionId: 'github|account-1',
    providerAccountId: 'provider_account:1',
    bucket: 'authored',
    state: { kind: 'neverSynced' },
    lastCompleteAt: null,
    teamMembership: null,
    ...overrides,
  }
}
