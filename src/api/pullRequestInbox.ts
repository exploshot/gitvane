import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/api/ipcCommands'
import { PR_INBOX_CONSTANTS } from '@/types/generated/bindings'
import type {
  NormalizedPullRequest,
  PrInboxAccountState,
  PrInboxAccountStatus,
  PrInboxBucket,
  PrInboxChangedEvent,
  PrInboxChangedRepository,
  PrInboxLastUsedFilter,
  PrInboxListRequest,
  PrInboxPage,
  PrInboxPollOutcome,
  PrInboxRow,
  PrInboxStaleReason,
  PrInboxSyncSummary,
  PrTeamMembershipStatus,
  PrTeamMembershipUnavailableReason,
  PrQueryState,
  PrReviewDecision,
  PullRequestReviewerDisplayKind,
  SavedPrInboxFilterDto,
  SavedPrInboxFilterInput,
  SavedPrInboxFilterPage,
  SavedPrViewOrigin,
} from '@/types/generated/bindings'
import {
  PR_INBOX_BUCKET_COPY,
  PR_INBOX_COPY,
  PR_INBOX_FAILURE_CODE_MAX_LENGTH,
  PR_INBOX_FAILURE_CODE_PATTERN,
  PR_INBOX_FAILURE_MESSAGE_MAX_LENGTH,
  PR_INBOX_HTTP_STATUS_MAX,
  PR_INBOX_HTTP_STATUS_MIN,
  PR_INBOX_STALE_REASON_COPY,
} from '@/constants/pullRequestInbox'

export const PR_INBOX_CHANGED_EVENT = PR_INBOX_CONSTANTS.changedEvent
export const PR_FACT_REFRESH_EVENT = 'pr-facts-refreshed'
export const PR_INBOX_LIST_LIMIT = PR_INBOX_CONSTANTS.listLimit

export interface PrFactRefreshEvent {
  providerAccountId: string
  outcome: 'succeeded' | { syncFailed: { errorCode: string | null } } | 'targetListingFailed'
}

export function isPrFactRefreshEvent(value: unknown): value is PrFactRefreshEvent {
  if (typeof value !== 'object' || value === null) return false
  const event = value as Record<string, unknown>
  const outcome = event.outcome
  const syncFailed = typeof outcome === 'object' && outcome !== null
    ? (outcome as Record<string, unknown>).syncFailed
    : null
  const hasSyncErrorCode = typeof syncFailed === 'object' && syncFailed !== null
    && (syncFailed as Record<string, unknown>).errorCode !== undefined
    && ((syncFailed as Record<string, unknown>).errorCode === null
      || typeof (syncFailed as Record<string, unknown>).errorCode === 'string')
  return typeof event.providerAccountId === 'string' && event.providerAccountId.length > 0
    && (outcome === 'succeeded' || outcome === 'targetListingFailed' || hasSyncErrorCode)
}

// see NGG-329: single seam for inbox IPC; provider-sourced rows are
// validated here before any store or component reads them.
export class PullRequestInboxApiError extends IpcApiError {}

const PULL_REQUEST_STATES = { open: true, merged: true, closed: true, locked: true } as const satisfies Record<PrQueryState, true>
const REVIEW_DECISIONS = { approved: true, changesRequested: true, reviewRequired: true } as const satisfies Record<PrReviewDecision, true>
const SAVED_FILTER_ORIGINS = { preset: true, custom: true } as const satisfies Record<SavedPrViewOrigin, true>
const TEAM_UNAVAILABLE_REASONS = {
  unsupportedProvider: true, endpointUnavailable: true, credentialNotAuthorized: true,
  teamLimitExceeded: true, invalidTeamResponse: true,
} as const satisfies Record<PrTeamMembershipUnavailableReason, true>
const PROVIDER_KINDS = { gitHub: true, gitLab: true } as const satisfies Record<PrInboxRow['providerKind'], true>
const REVIEWER_KINDS = { user: true, team: true } as const satisfies Record<PullRequestReviewerDisplayKind, true>

type Fields = Record<string, unknown>

function fields(value: unknown): value is Fields {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function text(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
}

function optionalText(value: unknown): value is string | null {
  return value === null || typeof value === 'string'
}

function integer(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value)
}

function count(value: unknown): value is number {
  return integer(value) && value >= 0
}

function optionalInteger(value: unknown): value is number | null {
  return value === null || integer(value)
}

function optionalCount(value: unknown): value is number | null {
  return value === null || count(value)
}

function member<T extends string>(values: Readonly<Record<T, unknown>>, value: unknown): value is T {
  return typeof value === 'string' && Object.hasOwn(values, value)
}

function isBucket(value: unknown): value is PrInboxBucket {
  return member(PR_INBOX_BUCKET_COPY, value)
}

function isPullRequestDisplay(value: unknown): boolean {
  return fields(value) && (value.draft === null || typeof value.draft === 'boolean')
    && optionalText(value.headBranch) && optionalText(value.baseBranch) && optionalText(value.ciRollup)
    && optionalCount(value.ciSuccessCount) && optionalCount(value.ciFailureCount) && optionalCount(value.ciPendingCount)
    && (value.reviewers === null || (Array.isArray(value.reviewers) && value.reviewers.every(reviewer =>
      fields(reviewer) && (reviewer.kind === null || member(REVIEWER_KINDS, reviewer.kind))
      && text(reviewer.login) && optionalText(reviewer.avatarUrl))))
    && optionalCount(value.commentCount) && optionalCount(value.additions) && optionalCount(value.deletions)
    && optionalCount(value.changedFileCount)
    && (value.labels === null || (Array.isArray(value.labels) && value.labels.every(label =>
      fields(label) && text(label.name) && optionalText(label.color))))
    && optionalText(value.description) && optionalCount(value.stackPosition)
}

function isPullRequest(value: unknown): value is NormalizedPullRequest {
  return fields(value) && text(value.id) && text(value.providerRepositoryId) && text(value.remotePullRequestId)
    && integer(value.number) && typeof value.title === 'string' && member(PULL_REQUEST_STATES, value.state)
    && text(value.headOid) && integer(value.fetchedAt) && optionalText(value.baseOid) && optionalText(value.author)
    && (value.labels === null || (Array.isArray(value.labels) && value.labels.every((label) => typeof label === 'string')))
    && (value.reviewDecision === null || member(REVIEW_DECISIONS, value.reviewDecision))
    && optionalInteger(value.providerUpdatedAt) && isPullRequestDisplay(value.display)
}

function isRow(value: unknown): value is PrInboxRow {
  return fields(value) && isPullRequest(value.pullRequest) && typeof value.isDraft === 'boolean'
    && optionalText(value.ciStatus) && optionalCount(value.additions)
    && optionalCount(value.deletions) && optionalCount(value.changesCount)
    && text(value.connectionId) && text(value.providerAccountId)
    && member(PROVIDER_KINDS, value.providerKind) && text(value.providerHost)
    && text(value.repositoryRemoteId) && text(value.repositoryFullPath)
}

function isAccountState(value: unknown): value is PrInboxAccountState {
  if (!fields(value)) return false
  switch (value.kind) {
    case 'neverSynced': case 'partial': case 'complete': case 'truncated': case 'reconnectRequired': case 'credentialPending': return true
    case 'failed': return isStaleReason(value.reason)
    default: return false
  }
}

function isStaleReason(value: unknown): value is PrInboxStaleReason {
  if (typeof value === 'string') return member(PR_INBOX_STALE_REASON_COPY, value)
  if (fields(value) && fields(value.rateLimited)) {
    return value.rateLimited.resetAt === null || integer(value.rateLimited.resetAt)
  }
  if (!fields(value) || !fields(value.provider)) return false
  const provider = value.provider
  return text(provider.code) && provider.code.length <= PR_INBOX_FAILURE_CODE_MAX_LENGTH
    && PR_INBOX_FAILURE_CODE_PATTERN.test(provider.code)
    && (provider.statusCode === null
      || (integer(provider.statusCode) && provider.statusCode >= PR_INBOX_HTTP_STATUS_MIN
        && provider.statusCode <= PR_INBOX_HTTP_STATUS_MAX))
    && text(provider.message) && provider.message.length <= PR_INBOX_FAILURE_MESSAGE_MAX_LENGTH
}

function isAccountStatus(value: unknown): value is PrInboxAccountStatus {
  return fields(value) && text(value.connectionId) && optionalText(value.providerAccountId)
    && (value.bucket === null || isBucket(value.bucket)) && isAccountState(value.state)
    && optionalInteger(value.lastCompleteAt) && isTeamMembership(value.teamMembership)
}

function isTeamMembership(value: unknown): value is PrTeamMembershipStatus | null {
  if (value === null) return true
  if (!fields(value)) return false
  switch (value.kind) {
    case 'refreshed': return count(value.teams)
    case 'current': return count(value.teams) && integer(value.refreshedAt)
    case 'refreshFailed': return text(value.detail)
    case 'unavailable': return member(TEAM_UNAVAILABLE_REASONS, value.reason)
    default: return false
  }
}

function isAccountStatuses(value: unknown): value is PrInboxAccountStatus[] {
  return Array.isArray(value) && value.every(isAccountStatus)
}

export function isPrInboxPage(value: unknown): value is PrInboxPage {
  return fields(value) && isBucket(value.bucket) && Array.isArray(value.items) && value.items.every(isRow)
    && count(value.authoredCount) && count(value.reviewRequestedCount) && typeof value.truncated === 'boolean'
    && count(value.allCount)
    && isAccountStatuses(value.accounts)
}

export function isPrInboxChangedEvent(value: unknown): value is PrInboxChangedEvent {
  return fields(value) && Array.isArray(value.connectionIds) && value.connectionIds.every(text)
    && Array.isArray(value.repositories) && value.repositories.every(isChangedRepository)
}

function isChangedRepository(value: unknown): value is PrInboxChangedRepository {
  return fields(value) && text(value.connectionId) && text(value.remoteId)
}

function isPollOutcome(value: unknown): value is PrInboxPollOutcome {
  return fields(value) && typeof value.changed === 'boolean' && count(value.nextPollAfterSeconds)
    && Array.isArray(value.accountPollIntervals)
    && value.accountPollIntervals.every((interval) => fields(interval) && text(interval.connectionId) && count(interval.seconds))
    && Array.isArray(value.changedConnectionIds) && value.changedConnectionIds.every(text)
    && Array.isArray(value.changedRepositories) && value.changedRepositories.every(isChangedRepository)
}

function isSyncSummary(value: unknown): value is PrInboxSyncSummary {
  return fields(value) && typeof value.changed === 'boolean' && isAccountStatuses(value.accounts)
}

function isFilterShape(value: unknown): boolean {
  return fields(value) && typeof value.includeDrafts === 'boolean' && (value.query === null || fields(value.query))
}

function isSavedFilter(value: unknown): value is SavedPrInboxFilterDto {
  return fields(value) && text(value.id) && typeof value.name === 'string' && isFilterShape(value.filter)
    && integer(value.sortOrder) && integer(value.updatedAt) && member(SAVED_FILTER_ORIGINS, value.origin)
}

function isSavedFilterPage(value: unknown): value is SavedPrInboxFilterPage {
  return fields(value) && Array.isArray(value.filters) && value.filters.every(isSavedFilter)
    && Array.isArray(value.rejected) && value.rejected.every((entry) => fields(entry) && text(entry.id))
    && count(value.limit) && typeof value.truncated === 'boolean'
}

function isLastUsed(value: unknown): value is PrInboxLastUsedFilter {
  return fields(value) && isBucket(value.bucket) && isFilterShape(value.filter)
    && optionalText(value.savedFilterId) && integer(value.updatedAt)
}

function validated<T>(value: unknown, guard: (candidate: unknown) => candidate is T): T {
  if (!guard(value)) throw new PullRequestInboxApiError({ code: 'validation', message: PR_INBOX_COPY.invalidPayload })
  return value
}

export async function sweepPullRequestInbox(): Promise<PrInboxSyncSummary> {
  return validated(unwrapIpc(await commands.sweepPullRequestInbox(), PullRequestInboxApiError), isSyncSummary)
}

export async function pollPullRequestInbox(): Promise<PrInboxPollOutcome> {
  return validated(unwrapIpc(await commands.pollPullRequestInbox(), PullRequestInboxApiError), isPollOutcome)
}

export async function listPullRequestInbox(request: Omit<PrInboxListRequest, 'providerAccountId' | 'connectionId'>
  & { providerAccountId?: string | null; connectionId?: string | null }): Promise<PrInboxPage> {
  const commandRequest = { ...request, providerAccountId: request.providerAccountId ?? null,
    connectionId: request.connectionId ?? null }
  const page = validated(unwrapIpc(await commands.listPullRequestInbox(commandRequest), PullRequestInboxApiError), isPrInboxPage)
  if (request.providerAccountId !== undefined && request.providerAccountId !== null
    && (page.accounts.some(account => account.providerAccountId !== request.providerAccountId)
      || page.items.some(row => row.providerAccountId !== request.providerAccountId))) {
    throw new PullRequestInboxApiError({ code: 'validation', message: PR_INBOX_COPY.invalidPayload })
  }
  if (request.connectionId !== undefined && request.connectionId !== null
    && (page.accounts.some(account => account.connectionId !== request.connectionId)
      || page.items.some(row => row.connectionId !== request.connectionId))) {
    throw new PullRequestInboxApiError({ code: 'validation', message: PR_INBOX_COPY.invalidPayload })
  }
  const seen = new Set<string>()
  const items = page.items.filter((row) => {
    const key = inboxRowIdentity(row)
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
  return { ...page, items }
}

export function inboxRowIdentity(row: PrInboxRow): string {
  return JSON.stringify([
    row.providerKind, row.providerHost, row.repositoryRemoteId,
    row.repositoryFullPath, row.pullRequest.number,
  ])
}

export async function listSavedPrInboxFilters(): Promise<SavedPrInboxFilterPage> {
  return validated(unwrapIpc(await commands.listSavedPrInboxFilters(), PullRequestInboxApiError), isSavedFilterPage)
}

export async function upsertSavedPrInboxFilter(filter: SavedPrInboxFilterInput): Promise<SavedPrInboxFilterDto> {
  return validated(unwrapIpc(await commands.upsertSavedPrInboxFilter(filter), PullRequestInboxApiError), isSavedFilter)
}

export async function deleteSavedPrInboxFilter(filterId: string): Promise<void> {
  unwrapIpc(await commands.deleteSavedPrInboxFilter(filterId), PullRequestInboxApiError)
}

export async function getPrInboxLastUsedFilter(): Promise<PrInboxLastUsedFilter | null> {
  const value = unwrapIpc(await commands.getPrInboxLastUsedFilter(), PullRequestInboxApiError)
  return value === null ? null : validated(value, isLastUsed)
}

export async function setPrInboxLastUsedFilter(lastUsed: PrInboxLastUsedFilter): Promise<PrInboxLastUsedFilter> {
  return validated(unwrapIpc(await commands.setPrInboxLastUsedFilter(lastUsed), PullRequestInboxApiError), isLastUsed)
}
