import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { PR_INBOX_BUCKETS, PR_INBOX_COPY, PR_INBOX_COUNT_ONLY_LIMIT, PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY, PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY, PR_INBOX_LIST_LIMIT, PR_INBOX_LOAD_ERROR_TOAST_KEY, PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY, PR_INBOX_SERVER_STAMPED_AT, PR_INBOX_RATE_LIMIT_COPY, PR_INBOX_SYNC_ERROR_TOAST_KEY, rateLimitFailureCopy } from '@/constants/pullRequestInbox'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { CREDENTIAL_CAUSE_KINDS, CREDENTIAL_CAUSES } from '@/utils/credentialCauses'
import { DASHBOARD_PR_EVENT_ERROR_KEY, DASHBOARD_PR_LOAD_ERROR_KEY } from '@/constants/dashboardPullRequests'
import { prInboxAccountFailureMessageKey, prInboxAccountRateLimitMessageKey } from '@/constants/pullRequestInboxMessages'
import { isPrInboxPage } from '@/api/pullRequestInbox'
import { prInboxDraftFromFilter, prInboxFilterFromDraft, usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useProvidersStore } from '@/stores/providers'
import { useWorkspaceStore } from '@/stores/workspace'
import { inboxAccountStatus, inboxPage, inboxRow, textFilter } from '@/tests/support/pullRequestInboxFixtures'
import type { IpcError, PrInboxLastUsedFilter, PrInboxPage, PullRequestDisplay, Result, SavedPrInboxFilterDto } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  sweepPullRequestInbox: vi.fn(),
  pollPullRequestInbox: vi.fn(),
  listPullRequestInbox: vi.fn(),
  listSavedPrInboxFilters: vi.fn(),
  upsertSavedPrInboxFilter: vi.fn(),
  deleteSavedPrInboxFilter: vi.fn(),
  getPrInboxLastUsedFilter: vi.fn(),
  setPrInboxLastUsedFilter: vi.fn(),
  rankPullRequestInbox: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands), PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })

const scoreBreakdown = [
  'reviewRequestedFromMe', 'mentionedMe', 'ciUrgency', 'draft', 'ageDays', 'diffSizeBucket', 'configuredTeammateAuthor',
].map((signal) => ({ signal, value: { kind: 'unavailable' }, weight: 0, contribution: 0 }))

function savedFilter(id: string, sortOrder: number): SavedPrInboxFilterDto {
  return { id, name: `Filter ${id}`, filter: textFilter(id, '', true), sortOrder, updatedAt: 1, origin: 'custom' }
}

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(mockCommands)) command.mockReset()
  mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
    ok(inboxPage(request.bucket, [inboxRow(1), inboxRow(2, { isDraft: true })])))
  mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: [], changed: false }))
  mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [], rejected: [], limit: 50, truncated: false }))
  mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok(null))
  mockCommands.setPrInboxLastUsedFilter.mockImplementation(async (lastUsed: PrInboxLastUsedFilter) => ok({ ...lastUsed, updatedAt: 5 }))
  mockCommands.rankPullRequestInbox.mockResolvedValue(ok({ policyVersion: 1, evaluatedAt: 1, rows: [], accounts: [], truncated: false }))
})

describe('pull request inbox store', () => {
  it('accepts a credential-pending account status in a provider page', () => {
    const page = inboxPage('authored', [inboxRow(1)], [
      inboxAccountStatus({ bucket: null, state: { kind: 'credentialPending' } }),
    ])
    expect(page.items.length).toBeGreaterThan(0)
    expect(page.accounts.length).toBeGreaterThan(0)
    expect(isPrInboxPage(page)).toBe(true)
  })

  it('validates cached provider display fields and rejects invalid counts', () => {
    const row = inboxRow(1)
    const page = inboxPage('authored', [row])
    expect(page.items.length).toBe(1)
    expect(isPrInboxPage(page)).toBe(true)
    const invalid = { ...page, items: [{ ...row, pullRequest: {
      ...row.pullRequest,
      display: { ...row.pullRequest.display, commentCount: -1 },
    } }] }
    expect(isPrInboxPage(invalid)).toBe(false)
  })
  it('requires a known reviewer kind or an unavailable kind in cached display', () => {
    const row = inboxRow(1)
    const display: PullRequestDisplay = { ...row.pullRequest.display, reviewers: [
      { kind: 'user', login: 'platform', avatarUrl: null },
      { kind: 'team', login: 'platform', avatarUrl: null },
    ] }
    const page = inboxPage('authored', [{ ...row, pullRequest: { ...row.pullRequest, display } }])
    expect(page.items.length).toBeGreaterThan(0)
    expect(isPrInboxPage(page)).toBe(true)
    const unavailable = { ...page, items: [{ ...row, pullRequest: { ...row.pullRequest, display: {
      ...display, reviewers: [{ kind: null, login: 'platform', avatarUrl: null }],
    } } }] }
    expect(isPrInboxPage(unavailable)).toBe(true)
    const invalid = { ...page, items: [{ ...row, pullRequest: { ...row.pullRequest, display: {
      ...display, reviewers: [{ kind: 'organization', login: 'platform', avatarUrl: null }],
    } } }] }
    expect(isPrInboxPage(invalid)).toBe(false)
    const missing = { ...page, items: [{ ...row, pullRequest: { ...row.pullRequest, display: {
      ...display, reviewers: [{ login: 'platform', avatarUrl: null }],
    } } }] }
    expect(isPrInboxPage(missing)).toBe(false)
  })
  it('refreshes the selected PR view and count after a changed manual sweep', async () => {
    const dashboard = usePullRequestDashboardStore()
    const views = useSavedPrViewsStore()
    const store = usePullRequestInboxStore()
    views.providerAccountId = 'provider_account:1'
    dashboard.activeView = { accountId: 'provider_account:1', filter: { state: 'open' } }
    const reload = vi.spyOn(dashboard, 'reload').mockResolvedValue(undefined)
    const refreshMatchCounts = vi.spyOn(views, 'refreshMatchCounts').mockResolvedValue(undefined)
    mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: [], changed: true }))

    await store.sweep()

    expect(reload).toHaveBeenCalledTimes(1)
    expect(refreshMatchCounts).toHaveBeenCalledTimes(1)
  })

  it('retains the sweep team outcome after the account page reloads', async () => {
    const status = inboxAccountStatus({ teamMembership: { kind: 'refreshFailed', detail: 'offline' } })
    mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: [status], changed: false }))
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [
      inboxAccountStatus({ state: { kind: 'complete' } }),
    ])))
    const store = usePullRequestInboxStore()
    await store.sweep()
    expect(store.lastSyncSummary?.accounts).toHaveLength(1)
    expect(store.accountStatuses).toHaveLength(1)
    expect(store.accountStatuses[0]?.teamMembership).toEqual(status.teamMembership)
  })

  it('ranks only rows represented by the current filtered page and retains unranked rows', async () => {
    const rankedFirst = inboxRow(1)
    const first = { ...rankedFirst, connectionId: 'github|reconnected-account-1' }
    const second = inboxRow(2)
    const unranked = inboxRow(3)
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [first, second, unranked])))
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      policyVersion: 1, evaluatedAt: 1, accounts: [], truncated: false,
      rows: [
        { row: rankedFirst, rankScore: 3, scoreBreakdown },
        { row: second, rankScore: 9, scoreBreakdown },
      ],
    }))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.rows.map((row) => row.pullRequest.number)).toEqual([2, 1, 3])
    expect(store.rows).toHaveLength(3)
  })

  it('clears the previous ranking when a later ranking request fails', async () => {
    const first = inboxRow(1)
    const second = inboxRow(2)
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [first, second])))
    mockCommands.rankPullRequestInbox.mockResolvedValueOnce(ok({
      policyVersion: 1, evaluatedAt: 1, accounts: [], truncated: false,
      rows: [
        { row: first, rankScore: 1, scoreBreakdown },
        { row: second, rankScore: 9, scoreBreakdown },
      ],
    })).mockRejectedValueOnce(new Error('ranking unavailable'))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.rankedRows.length).toBeGreaterThan(0)
    expect(store.rows.map((row) => row.pullRequest.number)).toEqual([2, 1])

    await store.load()

    expect(store.rankedRows).toEqual([])
    expect(store.rows.map((row) => row.pullRequest.number)).toEqual([1, 2])
    expect(useMessagesStore().items.find(message => message.key === 'pr-inbox-ranking')?.text).toBe(PR_INBOX_COPY.operationFailed)
  })

  it('loads every connected account into the authored bucket without forcing a sweep', async () => {
    const store = usePullRequestInboxStore()
    await store.initialize()
    await store.initialize()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith({ bucket: 'authored', filter: { query: null, includeDrafts: true }, limit: PR_INBOX_LIST_LIMIT, providerAccountId: null, connectionId: null })
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(store.rows).toHaveLength(2)
    expect(store.rows.filter((row) => row.isDraft)).toHaveLength(1)
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(0)
  })

  it('retries the initial inbox sweep after it fails for the same account', async () => {
    const incomplete = [inboxAccountStatus()]
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], incomplete)))
    mockCommands.sweepPullRequestInbox.mockRejectedValueOnce(new Error('offline'))
    const store = usePullRequestInboxStore()

    await store.initializeDashboard('account-1')

    expect(store.dashboardInitialRefreshKey).toBeNull()
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(1)
    await store.initializeDashboard('account-1')

    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(store.dashboardInitialRefreshKey).toBe('account-1')
  })

  it('refreshes both dashboard buckets through the inbox owner', async () => {
    const store = usePullRequestInboxStore()
    await store.loadDashboard()
    mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: [], changed: false }))

    await store.refreshDashboard()

    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(store.dashboardPages.authored?.bucket).toBe('authored')
    expect(store.dashboardPages.reviewRequested?.bucket).toBe('reviewRequested')
  })

  it('drops stale dashboard page responses', async () => {
    const store = usePullRequestInboxStore()
    let releaseFirst!: (value: unknown) => void
    mockCommands.listPullRequestInbox.mockImplementationOnce(() => new Promise(resolve => { releaseFirst = resolve }))
    const staleLoad = store.loadDashboard()
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [inboxRow(request.bucket === 'authored' ? 2 : 3)])))

    await store.loadDashboard()
    releaseFirst(ok(inboxPage('reviewRequested', [inboxRow(1)])))
    await staleLoad

    expect(store.dashboardPages.reviewRequested?.items[0]?.pullRequest.number).toBe(3)
    expect(store.dashboardPages.authored?.items[0]?.pullRequest.number).toBe(2)
  })

  it('publishes a dashboard load failure once in the message centre', async () => {
    mockCommands.listPullRequestInbox.mockRejectedValue(new Error('offline'))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()

    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.filter(item => item.key === DASHBOARD_PR_LOAD_ERROR_KEY)).toHaveLength(1)
    expect(store.dashboardError).not.toBeNull()
  })

  it('dismisses only the recovered dashboard load failure after a successful reload', async () => {
    const store = usePullRequestInboxStore()
    mockCommands.listPullRequestInbox.mockRejectedValueOnce(new Error('offline'))
    await store.loadDashboard()
    store.reportDashboardEventError('event offline')
    const messages = useMessagesStore()
    const toasts = useToastStore()
    expect(messages.items).toHaveLength(2)
    expect(toasts.items).toHaveLength(2)

    await store.loadDashboard()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(store.dashboardError).toBeNull()
    expect(messages.items.map(item => item.key)).toEqual([DASHBOARD_PR_EVENT_ERROR_KEY])
    expect(toasts.items.map(item => item.key)).toEqual([DASHBOARD_PR_EVENT_ERROR_KEY])
    expect(messages.items.some(item => item.key === DASHBOARD_PR_LOAD_ERROR_KEY)).toBe(false)
  })

  it('publishes each failed account bucket as its own unit', async () => {
    const failed = inboxAccountStatus({ state: { kind: 'failed', reason: 'authentication' } })
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [{ ...failed, bucket: request.bucket }])))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()

    const messages = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-account')
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(2)
    expect(new Set(messages.map(item => item.identity.subject)).size).toBe(2)
  })

  it('publishes a review-requested failure after an authored completion', async () => {
    const complete = inboxAccountStatus({ bucket: 'authored', state: { kind: 'complete' } })
    const failed = inboxAccountStatus({ bucket: 'reviewRequested', state: { kind: 'failed', reason: 'authentication' } })
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [request.bucket === 'authored' ? complete : failed])))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()

    const messages = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-account')
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
  })

  it('keeps an authored failure after a review-requested completion', async () => {
    const failed = inboxAccountStatus({ bucket: 'authored', state: { kind: 'failed', reason: 'authentication' } })
    const complete = inboxAccountStatus({ bucket: 'reviewRequested', state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [request.bucket === 'authored' ? failed : complete])))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()

    const messages = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-account')
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.key).toBe(prInboxAccountFailureMessageKey(failed.connectionId, 'authored'))
  })

  it('dismisses a failed account and toast after a later complete refresh', async () => {
    const connectionId = 'github|account-1'
    const failureKeys = PR_INBOX_BUCKETS.map(bucket => prInboxAccountFailureMessageKey(connectionId, bucket))
    const otherFailureKeys = PR_INBOX_BUCKETS.map(bucket => prInboxAccountFailureMessageKey('github|account-2', bucket))
    let complete = false
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [
        inboxAccountStatus({ connectionId, bucket: request.bucket,
          state: complete ? { kind: 'complete' } : { kind: 'failed', reason: 'authentication' } }),
        inboxAccountStatus({ connectionId: 'github|account-2', providerAccountId: 'provider_account:2', bucket: request.bucket,
          state: { kind: 'failed', reason: 'authentication' } }),
      ])))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()
    expect(useMessagesStore().items.filter(item => failureKeys.includes(item.key))).toHaveLength(2)
    expect(useMessagesStore().items.filter(item => otherFailureKeys.includes(item.key))).toHaveLength(2)
    expect(useToastStore().items.filter(item => failureKeys.includes(item.key))).toHaveLength(2)
    complete = true
    await store.loadDashboard()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(useMessagesStore().items.filter(item => failureKeys.includes(item.key))).toHaveLength(0)
    expect(useToastStore().items.filter(item => failureKeys.includes(item.key))).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => otherFailureKeys.includes(item.key))).toHaveLength(2)
  })

  it('keeps each failed inbox bucket when the other bucket fails on refresh', async () => {
    const connectionId = 'github|account-1'
    let failedBucket: 'authored' | 'reviewRequested' = 'authored'
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], request.bucket === failedBucket
        ? [inboxAccountStatus({ connectionId, bucket: request.bucket, state: { kind: 'failed', reason: 'authentication' } })]
        : [])))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()
    failedBucket = 'reviewRequested'
    await store.loadDashboard()

    const messages = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-account')
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(2)
    expect(messages.map(message => message.key)).toEqual([
      prInboxAccountFailureMessageKey(connectionId, 'authored'),
      prInboxAccountFailureMessageKey(connectionId, 'reviewRequested'),
    ])
  })

  it('keeps both failed bucket reasons when its failure reason changes', async () => {
    let reason: 'authentication' | { rateLimited: { resetAt: number | null } } = 'authentication'
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], request.bucket === 'authored'
        ? [inboxAccountStatus({ bucket: 'authored', state: { kind: 'failed', reason } })] : [])))
    const store = usePullRequestInboxStore()
    await store.loadDashboard()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    const messageId = messages.items[0]!.id
    const toastId = toasts.items[0]!.id
    reason = { rateLimited: { resetAt: null } }
    await store.loadDashboard()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(messages.items).toMatchObject([
      { id: messageId, count: 1 },
      { count: 1, text: rateLimitFailureCopy('Provider', null) },
    ])
    expect(messages.items[1]?.id).not.toBe(messageId)
    expect(toasts.items).toHaveLength(2)
    expect(toasts.items[0]?.id).toBe(toastId)
  })

  it('keeps one message and one toast across repeated rate-limited refreshes and moves its reset time in place', async () => {
    const REFRESH_COUNT = 4
    const FIRST_RESET_SECONDS = 1_700_000_000
    const LATER_RESET_SECONDS = FIRST_RESET_SECONDS + 600
    let resetAt = FIRST_RESET_SECONDS
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], request.bucket === 'authored'
        ? [inboxAccountStatus({ bucket: 'authored', state: { kind: 'failed', reason: { rateLimited: { resetAt } } } })] : [])))
    const store = usePullRequestInboxStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    for (let refresh = 0; refresh < REFRESH_COUNT; refresh += 1) {
      if (refresh === REFRESH_COUNT - 1) resetAt = LATER_RESET_SECONDS
      await store.loadDashboard()
    }
    expect(mockCommands.listPullRequestInbox.mock.calls.length).toBeGreaterThanOrEqual(REFRESH_COUNT)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    expect(messages.items[0]?.text).toBe(rateLimitFailureCopy('Provider', LATER_RESET_SECONDS))
    expect(messages.items[0]?.text).not.toBe(rateLimitFailureCopy('Provider', FIRST_RESET_SECONDS))
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.message).toBe(messages.items[0]?.text)
  })

  it('raises one message and one toast when both buckets of an account are rate limited', async () => {
    const RESET_SECONDS = 1_700_000_000
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [inboxAccountStatus({ bucket: request.bucket,
        state: { kind: 'failed', reason: { rateLimited: { resetAt: RESET_SECONDS } } } })])))
    const store = usePullRequestInboxStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    await store.loadDashboard()
    await store.loadDashboard()
    const bucketsReported = new Set(mockCommands.listPullRequestInbox.mock.calls
      .map(([request]) => request.bucket))
    expect(bucketsReported.size).toBe(PR_INBOX_BUCKETS.length)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(rateLimitFailureCopy('Provider', RESET_SECONDS))
    expect(toasts.items).toHaveLength(1)
  })

  it('dismisses the rate-limit message when its account disconnects', async () => {
    const RESET_SECONDS = 1_700_000_000
    const connectionId = 'github|account-1'
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [inboxAccountStatus({
      connectionId, bucket: 'authored', state: { kind: 'failed', reason: { rateLimited: { resetAt: RESET_SECONDS } } } })])))
    const store = usePullRequestInboxStore()
    store.bucket = 'authored'
    const messages = useMessagesStore()
    await store.load()
    const rateLimitKey = prInboxAccountRateLimitMessageKey(connectionId)
    expect(messages.items.filter(item => item.key === rateLimitKey)).toHaveLength(1)
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [])))

    await store.refreshAccountStatuses()

    expect(store.accountStatuses).toHaveLength(0)
    expect(messages.items.filter(item => item.key === rateLimitKey)).toHaveLength(0)
  })

  it('keeps the rate-limit message and toast while another bucket is still limited and dismisses once none is', async () => {
    const RESET_SECONDS = 1_700_000_000
    const connectionId = 'github|account-1'
    let limitedBucket: 'authored' | 'reviewRequested' | null = 'authored'
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [inboxAccountStatus({ connectionId, bucket: request.bucket,
        state: request.bucket === limitedBucket
          ? { kind: 'failed', reason: { rateLimited: { resetAt: RESET_SECONDS } } } : { kind: 'complete' } })])))
    const store = usePullRequestInboxStore()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    const rateLimitKey = prInboxAccountRateLimitMessageKey(connectionId)
    await store.loadDashboard()
    expect(messages.items.filter(item => item.key === rateLimitKey)).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    const toastId = toasts.items[0]!.id

    store.bucket = 'reviewRequested'
    await store.load()

    expect(messages.items.filter(item => item.key === rateLimitKey)).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.id).toBe(toastId)

    limitedBucket = null
    await store.loadDashboard()

    expect(messages.items.filter(item => item.key === rateLimitKey)).toHaveLength(0)
  })

  it('words the rate-limit message with the reset clock time', () => {
    const RESET_SECONDS = 1_700_000_000
    const time = PR_INBOX_RATE_LIMIT_COPY.clock(RESET_SECONDS)
    expect(time).toMatch(/\d{1,2}\D\d{2}/)
    expect(rateLimitFailureCopy('GitHub', RESET_SECONDS)).toBe(`GitHub rate limit reached; refreshing resumes at ${time}`)
    expect(rateLimitFailureCopy('GitHub', null)).toBe(PR_INBOX_RATE_LIMIT_COPY.resumesLater('GitHub'))
  })

  it('retains an account failure entry and toast while credentials are pending', async () => {
    const connectionId = 'github|account-1'
    const failureKey = prInboxAccountFailureMessageKey(connectionId, 'authored')
    let credentialsPending = false
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [inboxAccountStatus({ connectionId, bucket: request.bucket,
        state: credentialsPending ? { kind: 'credentialPending' } : { kind: 'failed', reason: 'authentication' } })])))
    const store = usePullRequestInboxStore()

    await store.loadDashboard()
    useToastStore().show({ key: failureKey, kind: 'error', message: PR_INBOX_COPY.failed('authentication'), journaled: true })
    expect(useMessagesStore().items.some(message => message.key === failureKey)).toBe(true)
    expect(useToastStore().items.some(toast => toast.key === failureKey)).toBe(true)
    credentialsPending = true

    await store.loadDashboard()

    expect(useMessagesStore().items.some(message => message.key === failureKey)).toBe(true)
    expect(useToastStore().items.some(toast => toast.key === failureKey)).toBe(true)
  })

  it('reloads account status after an unchanged sweep so a new failure becomes visible', async () => {
    const complete: PrInboxPage['accounts'] = [{ connectionId: 'github|account-1', providerAccountId: 'provider_account:1', bucket: 'authored', state: { kind: 'complete' }, lastCompleteAt: 1, teamMembership: null }]
    const failed: PrInboxPage['accounts'] = [{ ...complete[0], state: { kind: 'failed', reason: 'authentication' } }]
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [inboxRow(1)], complete)))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.failedAccounts).toHaveLength(0)
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [inboxRow(1)], failed)))
    mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: failed, changed: false }))
    await store.sweep()
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(store.failedAccounts).toHaveLength(1)
    expect(useMessagesStore().items.some(message => message.key === PR_INBOX_SYNC_ERROR_TOAST_KEY)).toBe(false)
  })

  it('refreshes both bucket account statuses atomically without clearing rows', async () => {
    const complete = inboxAccountStatus({ state: { kind: 'complete' } })
    const failed = inboxAccountStatus({ state: { kind: 'failed', reason: 'authentication' } })
    const store = usePullRequestInboxStore()
    store.bucket = null
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [inboxRow(request.bucket === 'authored' ? 1 : 2)], [
        { ...complete, bucket: request.bucket },
      ])))
    await store.load()
    const authoredItems = store.pages.authored?.items
    const reviewItems = store.pages.reviewRequested?.items
    const rows = store.rows
    let finishAuthored!: (value: unknown) => void
    let finishReview!: (value: unknown) => void
    mockCommands.listPullRequestInbox.mockImplementation((request: { bucket: 'authored' | 'reviewRequested' }) =>
      new Promise((resolve) => {
        if (request.bucket === 'authored') finishAuthored = resolve
        else finishReview = resolve
      }))

    const refreshing = store.refreshAccountStatuses()
    expect(store.loading).toBe(false)
    expect(store.rows).toEqual(rows)
    expect(store.pages.authored?.items).toBe(authoredItems)
    finishAuthored(ok(inboxPage('authored', [], [{ ...failed, bucket: 'authored' }])))
    await flushPromises()
    expect(store.failedAccounts).toHaveLength(0)
    expect(store.rows).toEqual(rows)
    finishReview(ok(inboxPage('reviewRequested', [], [{ ...failed, bucket: 'reviewRequested' }])))
    await refreshing

    expect(store.failedAccounts).toHaveLength(2)
    expect(store.rows).toEqual(rows)
    expect(store.pages.authored?.items).toBe(authoredItems)
    expect(store.pages.reviewRequested?.items).toBe(reviewItems)
    expect(mockCommands.listPullRequestInbox).toHaveBeenLastCalledWith({
      bucket: 'reviewRequested', filter: { query: null, includeDrafts: true }, limit: PR_INBOX_COUNT_ONLY_LIMIT,
      providerAccountId: null,
      connectionId: null,
    })
  })

  it('retries only the account whose status refresh failed', async () => {
    const first = inboxAccountStatus({ state: { kind: 'complete' } })
    const second = inboxAccountStatus({ connectionId: 'github|account-2', providerAccountId: 'provider_account:2',
      state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [inboxRow(1)], [first, second])))
    const store = usePullRequestInboxStore()
    store.bucket = 'authored'
    await store.load()
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { providerAccountId: string }) =>
      request.providerAccountId === first.providerAccountId
        ? { status: 'error', error: { code: 'provider', message: 'Account one failed' } }
        : ok(inboxPage('authored', [], [second])))

    await store.refreshAccountStatuses({ providerAccountId: first.providerAccountId, connectionId: null })

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    const failures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.failure?.provider).toBe(first.providerAccountId)
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue(ok(inboxPage('authored', [], [first])))
    await useMessagesStore().act(failures[0]!.id)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith({
      bucket: 'authored', filter: { query: null, includeDrafts: true }, limit: PR_INBOX_COUNT_ONLY_LIMIT,
      providerAccountId: first.providerAccountId,
      connectionId: null,
    })
    expect(store.accountStatuses.map(account => account.providerAccountId)).toEqual([
      second.providerAccountId, first.providerAccountId,
    ])
    expect(store.statusRefreshError).toBeNull()
  })

  it('refreshes and retries a null-ID account alongside a scoped account', async () => {
    const known = inboxAccountStatus({ state: { kind: 'complete' } })
    const reconnect = inboxAccountStatus({ connectionId: 'github|reconnect', providerAccountId: null,
      state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [inboxRow(1)], [known, reconnect])))
    const store = usePullRequestInboxStore()
    store.bucket = 'authored'
    await store.load()
    const knownUpdated = { ...known, state: { kind: 'failed' as const, reason: 'authentication' as const } }
    const reconnectUpdated = { ...reconnect, state: { kind: 'reconnectRequired' as const } }
    let unscopedAttempts = 0
    mockCommands.listPullRequestInbox.mockClear().mockImplementation(async (request: { bucket: 'authored'; providerAccountId: string | null }) => {
      if (request.providerAccountId !== null) return ok(inboxPage('authored', [], [knownUpdated]))
      unscopedAttempts += 1
      return unscopedAttempts === 1
        ? { status: 'error', error: { code: 'provider', message: 'Reconnect status unavailable' } }
        : ok(inboxPage('authored', [], [reconnectUpdated]))
    })

    await store.refreshAccountStatuses({ providerAccountId: known.providerAccountId, connectionId: null })
    await store.refreshAccountStatuses({ providerAccountId: null, connectionId: reconnect.connectionId })

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith({
      bucket: 'authored', filter: { query: null, includeDrafts: true }, limit: PR_INBOX_COUNT_ONLY_LIMIT,
      providerAccountId: null,
      connectionId: reconnect.connectionId,
    })
    const failures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures.length).toBeGreaterThan(0)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.failure?.provider).toBeNull()
    mockCommands.listPullRequestInbox.mockClear()
    await useMessagesStore().act(failures[0]!.id)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith({
      bucket: 'authored', filter: { query: null, includeDrafts: true }, limit: PR_INBOX_COUNT_ONLY_LIMIT,
      providerAccountId: null,
      connectionId: reconnect.connectionId,
    })
    expect(store.accountStatuses).toEqual([knownUpdated, reconnectUpdated])
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
  })

  it('keeps a reconnecting account when its retry returns a provider ID', async () => {
    const reconnect = inboxAccountStatus({ connectionId: 'github|reconnect', providerAccountId: null,
      state: { kind: 'reconnectRequired' } })
    const connected = inboxAccountStatus({ connectionId: reconnect.connectionId,
      providerAccountId: 'provider_account:reconnected', state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [inboxRow(1)], [reconnect])))
    const store = usePullRequestInboxStore()
    await store.load()
    const rows = store.rows
    mockCommands.listPullRequestInbox.mockResolvedValueOnce({ status: 'error',
      error: { code: 'provider', message: 'Reconnect status unavailable' } })

    await store.refreshAccountStatuses({ providerAccountId: null, connectionId: reconnect.connectionId })

    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(1)
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue(ok(inboxPage('authored', [], [connected])))
    await messages.act(failures[0]!.id)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith({
      bucket: 'authored', filter: { query: null, includeDrafts: true }, limit: PR_INBOX_COUNT_ONLY_LIMIT,
      providerAccountId: null, connectionId: reconnect.connectionId,
    })
    expect(store.accountStatuses).toEqual([connected])
    expect(store.rows).toEqual(rows)
    expect(messages.items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
    expect(store.statusRefreshError).toBeNull()
  })

  it('keeps rows and an existing toast stable across repeated background list failures', async () => {
    const store = usePullRequestInboxStore()
    await store.load()
    const rows = store.rows
    const toastStore = useToastStore()
    toastStore.show({ key: PR_INBOX_LOAD_ERROR_TOAST_KEY, kind: 'error', message: PR_INBOX_COPY.operationFailed })
    const toastId = toastStore.items.find(toast => toast.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)?.id
    mockCommands.listPullRequestInbox.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Still unavailable' },
    })

    await store.refreshAccountStatuses()
    await store.refreshAccountStatuses()

    expect(store.loading).toBe(false)
    expect(store.rows).toEqual(rows)
    expect(store.statusRefreshError).toBe(PR_INBOX_COPY.operationFailed)
    expect(store.error).toBeNull()
    expect(toastStore.items.find(toast => toast.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)?.id).toBe(toastId)
    const statusKey = `pr-inbox-status-refresh:${JSON.stringify([null, null])}`
    expect(useMessagesStore().items.filter(message => message.key === statusKey)).toHaveLength(1)
    expect(useMessagesStore().items.find(message => message.key === statusKey)?.count).toBe(2)
    expect(useMessagesStore().items.find(message => message.key === statusKey)?.action?.label).toBe(PR_INBOX_COPY.refresh)
    expect(toastStore.items.find(toast => toast.key === statusKey)).toBeUndefined()

    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [])))
    const failure = useMessagesStore().items.find(message => message.key === statusKey)
    if (failure === undefined) throw new Error('Expected account status failure')
    await useMessagesStore().act(failure.id)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(store.statusRefreshError).toBeNull()
  })

  it('dismisses only the recovered account-status refresh failure', async () => {
    const store = usePullRequestInboxStore()
    await store.load()
    mockCommands.listPullRequestInbox.mockRejectedValueOnce(new Error('offline'))
    await store.refreshAccountStatuses()
    const messages = useMessagesStore()
    const toasts = useToastStore()
    messages.add({ key: 'unrelated-status-refresh',
      identity: { kind: 'pr-inbox-status-refresh', subject: 'reviewRequested' },
      severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.operationFailed })
    expect(messages.items).toHaveLength(2)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.key).toBe('unrelated-status-refresh')

    await store.refreshAccountStatuses()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(3)
    expect(store.statusRefreshError).toBeNull()
    expect(messages.items).toMatchObject([{ identity: { kind: 'pr-inbox-status-refresh', subject: 'reviewRequested' } }])
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.key).toBe(messages.items[0]?.key)
  })

  it('discards account status returned after a newer full load', async () => {
    const store = usePullRequestInboxStore()
    await store.load()
    let finishStatus!: (value: unknown) => void
    mockCommands.listPullRequestInbox.mockImplementationOnce(() => new Promise((resolve) => { finishStatus = resolve }))
      .mockResolvedValueOnce(ok(inboxPage('authored', [inboxRow(7)], [
        inboxAccountStatus({ state: { kind: 'reconnectRequired' } }),
      ])))

    const refreshing = store.refreshAccountStatuses()
    await store.load()
    finishStatus(ok(inboxPage('authored', [], [
      inboxAccountStatus({ state: { kind: 'failed', reason: 'offline' } }),
    ])))
    await refreshing

    expect(store.rows.map(row => row.pullRequest.number)).toEqual([7])
    expect(useMessagesStore().items.some(message => message.text === PR_INBOX_COPY.reconnect)).toBe(true)
    expect(store.failedAccounts).toHaveLength(0)
  })

  it('reports an account with no stored sweep status as never synced, not partial', async () => {
    const neverSynced = [inboxAccountStatus({ bucket: 'authored' }), inboxAccountStatus({ bucket: 'reviewRequested' })]
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [], neverSynced)))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.neverSyncedAccounts).toHaveLength(1)
    expect(store.neverSyncedAccounts.at(0)?.state.kind).toBe('neverSynced')
    expect(store.failedAccounts).toHaveLength(0)
  })

  it('keeps a sweep failure visible after the follow-up reload succeeds', async () => {
    mockCommands.sweepPullRequestInbox.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Sweep rejected' } })
    const store = usePullRequestInboxStore()
    await store.sweep()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(store.rows).toHaveLength(2)
    expect(useMessagesStore().items.find(message => message.key === PR_INBOX_SYNC_ERROR_TOAST_KEY)?.text).toBe(PR_INBOX_COPY.syncFailed(PR_INBOX_COPY.operationFailed))
    expect(store.syncing).toBe(false)
  })

  it('shows a keyed toast for manual sweep failures until a successful sweep', async () => {
    mockCommands.sweepPullRequestInbox.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Sweep rejected' } })
    const store = usePullRequestInboxStore()
    await store.sweep()
    expect(useToastStore().items.find(toast => toast.key === PR_INBOX_SYNC_ERROR_TOAST_KEY)?.message).toBe(PR_INBOX_COPY.syncFailed(PR_INBOX_COPY.operationFailed))
    await store.sweep()
    expect(useToastStore().items.filter(toast => toast.key === PR_INBOX_SYNC_ERROR_TOAST_KEY)).toHaveLength(1)
    mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: [], changed: false }))
    await store.sweep()
    expect(useToastStore().items.find(toast => toast.key === PR_INBOX_SYNC_ERROR_TOAST_KEY)).toBeUndefined()
  })

  it('uses backend deduplicated counts for the inbox and hidden filter message', async () => {
    const duplicate = inboxRow(1, { connectionId: 'github|account-2', providerAccountId: 'provider_account:2' })
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested'; filter: { query: unknown } }) =>
      ok(request.bucket === 'reviewRequested' && request.filter.query === null
        ? { ...inboxPage('reviewRequested', [inboxRow(1), duplicate]), reviewRequestedCount: 1 }
        : inboxPage(request.bucket, [])))
    const store = usePullRequestInboxStore()
    store.bucket = 'reviewRequested'
    await store.load()
    expect(store.page?.reviewRequestedCount).toBe(1)
    expect(store.rows).toHaveLength(1)
    expect(store.counts.reviewRequested).toBe(1)
    await store.loadDashboard()
    expect(store.dashboardPages.reviewRequested?.reviewRequestedCount).toBe(1)
    expect(store.dashboardPages.reviewRequested?.items).toHaveLength(1)
    await store.applyFilter(textFilter('different', '', true))
    expect(store.counts.reviewRequested).toBe(0)
    expect(store.hiddenCount).toBe(1)
  })

  it('toasts a mapped load failure when applying a filter', async () => {
    mockCommands.listPullRequestInbox.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Provider details' },
    })
    const store = usePullRequestInboxStore()
    await store.applyFilter(textFilter('widget', '', true))
    expect(store.error).toBe(PR_INBOX_COPY.operationFailed)
    expect(useToastStore().items.find((toast) => toast.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)?.message)
      .toBe(PR_INBOX_COPY.operationFailed)
    expect(useToastStore().items.some((toast) => toast.message.includes('Provider details'))).toBe(false)
  })

  it('keeps a selection made while the last-used filter is still restoring', async () => {
    let release!: (value: unknown) => void
    mockCommands.getPrInboxLastUsedFilter.mockImplementation(() => new Promise((resolve) => { release = resolve }))
    const store = usePullRequestInboxStore()
    const initializing = store.initialize()
    await store.selectBucket('reviewRequested')
    release(ok({ bucket: 'authored', filter: textFilter('old', '', true), savedFilterId: null, updatedAt: 3 }))
    await initializing
    expect(store.restored).toBe(true)
    expect(store.bucket).toBe('reviewRequested')
    expect(store.filter).toEqual({ query: null, includeDrafts: true })
  })

  it('persists last-used writes in call order so the newest selection wins', async () => {
    const pending: Array<() => void> = []
    const persisted: PrInboxLastUsedFilter['bucket'][] = []
    mockCommands.setPrInboxLastUsedFilter.mockImplementation((lastUsed: PrInboxLastUsedFilter) =>
      new Promise((resolve) => {
        persisted.push(lastUsed.bucket)
        pending.push(() => resolve(ok({ ...lastUsed, updatedAt: 5 })))
      }))
    const store = usePullRequestInboxStore()
    const first = store.selectBucket('reviewRequested')
    const second = store.selectBucket('authored')
    await vi.waitFor(() => expect(pending).toHaveLength(1))
    expect(mockCommands.setPrInboxLastUsedFilter).toHaveBeenCalledTimes(1)
    pending[0]?.()
    await vi.waitFor(() => expect(pending).toHaveLength(2))
    pending[1]?.()
    await Promise.all([first, second])
    expect(persisted).toEqual(['reviewRequested', 'authored'])
  })

  it('creates a new saved filter when a different name is saved over a selected one', async () => {
    const selected = savedFilter('a', 0)
    mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [selected], rejected: [], limit: 50, truncated: false }))
    mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok({ bucket: 'authored', filter: selected.filter, savedFilterId: 'a', updatedAt: 1 }))
    const store = usePullRequestInboxStore()
    await store.initialize()
    expect(store.savedFilterId).toBe('a')
    mockCommands.upsertSavedPrInboxFilter.mockResolvedValueOnce(ok(savedFilter('b', 1)))
    await store.saveFilter('Other name')
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenLastCalledWith(expect.objectContaining({ id: null, name: 'Other name', sortOrder: 1 }))
    await store.selectSavedFilter('a')
    mockCommands.upsertSavedPrInboxFilter.mockResolvedValueOnce(ok(selected))
    await store.saveFilter(selected.name)
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenLastCalledWith(expect.objectContaining({ id: 'a', name: selected.name, sortOrder: 0 }))
    expect(store.savedFilters.map((entry) => entry.id)).toEqual(['a', 'b'])
  })

  it('keeps a newer selection when an earlier filter save resolves', async () => {
    let resolveSave!: (value: Result<SavedPrInboxFilterDto, IpcError>) => void
    mockCommands.upsertSavedPrInboxFilter.mockReturnValue(new Promise(resolve => { resolveSave = resolve }))
    const store = usePullRequestInboxStore()
    const oldFilter = textFilter('old', '', true)
    const newFilter = textFilter('new', '', true)
    await store.applyFilter(oldFilter)
    const saving = store.saveFilter('Old')

    await store.applyFilter(newFilter)
    resolveSave(ok({ ...savedFilter('old', 0), filter: oldFilter }))
    await saving

    expect(store.filter).toEqual(newFilter)
    expect(store.savedFilterId).toBeNull()
    expect(mockCommands.setPrInboxLastUsedFilter).toHaveBeenLastCalledWith(expect.objectContaining({
      filter: newFilter, savedFilterId: null,
    }))
  })

  it('ignores a save failure after the selection changes', async () => {
    let rejectSave!: (reason: Error) => void
    mockCommands.upsertSavedPrInboxFilter.mockReturnValue(new Promise((_resolve, reject) => { rejectSave = reject }))
    const store = usePullRequestInboxStore()
    await store.applyFilter(textFilter('old', '', true))
    const saving = store.saveFilter('Old')

    await store.applyFilter(textFilter('new', '', true))
    rejectSave(new Error('Old save failed'))
    await saving

    expect(store.error).toBeNull()
    expect(store.savedFilterId).toBeNull()
  })

  it('keeps the later save when the earlier save resolves last', async () => {
    const pending: Array<(value: Result<SavedPrInboxFilterDto, IpcError>) => void> = []
    mockCommands.upsertSavedPrInboxFilter.mockImplementation(() => new Promise((resolve) => { pending.push(resolve) }))
    const store = usePullRequestInboxStore()
    const first = store.saveFilter('First')
    const second = store.saveFilter('Second')
    expect(pending).toHaveLength(2)

    pending[1]?.(ok({ ...savedFilter('second', 1), name: 'Second' }))
    await second
    pending[0]?.(ok({ ...savedFilter('first', 0), name: 'First' }))
    await first

    expect(store.savedFilterId).toBe('second')
    expect(store.savedFilters.map((entry) => entry.id)).toEqual(['second'])
    expect(mockCommands.setPrInboxLastUsedFilter).toHaveBeenCalledTimes(1)
    expect(mockCommands.setPrInboxLastUsedFilter).toHaveBeenCalledWith(expect.objectContaining({ savedFilterId: 'second' }))
  })

  it('shows a mapped toast and keeps saved filters unchanged when saving fails', async () => {
    const existing = savedFilter('existing', 0)
    mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [existing], rejected: [], limit: 50, truncated: false }))
    mockCommands.upsertSavedPrInboxFilter.mockRejectedValue(new Error('Storage details'))
    const store = usePullRequestInboxStore()
    await store.restoreLastUsed()

    await store.saveFilter('New filter')

    expect(store.savedFilters).toEqual([existing])
    expect(useToastStore().items.find(toast => toast.key === PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY)?.message)
      .toBe(PR_INBOX_COPY.saveFilterFailed)
    expect(useToastStore().items.some(toast => toast.message.includes('Storage details'))).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.saveFilterFailed)).toHaveLength(1)
  })

  it('publishes a missing saved filter once from the store action', async () => {
    const store = usePullRequestInboxStore()

    await store.selectSavedFilter('missing')

    expect(store.error).toBe(PR_INBOX_COPY.operationFailed)
    expect(useMessagesStore().items).toMatchObject([{ text: PR_INBOX_COPY.operationFailed, count: 1 }])
  })

  it('shows a mapped toast and keeps saved filters unchanged when deletion fails', async () => {
    const existing = savedFilter('existing', 0)
    mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [existing], rejected: [], limit: 50, truncated: false }))
    mockCommands.deleteSavedPrInboxFilter.mockRejectedValue(new Error('Storage details'))
    const store = usePullRequestInboxStore()
    await store.restoreLastUsed()

    await store.deleteFilter(existing.id)

    expect(store.savedFilters).toEqual([existing])
    expect(useToastStore().items.find(toast => toast.key === PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY)?.message)
      .toBe(PR_INBOX_COPY.deleteFilterFailed)
    expect(useToastStore().items.some(toast => toast.message.includes('Storage details'))).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.deleteFilterFailed)).toHaveLength(1)
  })

  it('shows a mapped toast when remembering an applied filter fails', async () => {
    mockCommands.setPrInboxLastUsedFilter.mockRejectedValue(new Error('Storage details'))
    const store = usePullRequestInboxStore()
    const filter = textFilter('widget', '', true)

    await store.applyFilter(filter)

    expect(store.filter).toEqual(filter)
    expect(useToastStore().items.find(toast => toast.key === PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY)?.message)
      .toBe(PR_INBOX_COPY.lastUsedFilterFailed)
    expect(useToastStore().items.some(toast => toast.message.includes('Storage details'))).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.lastUsedFilterFailed)).toHaveLength(1)
  })

  it('switches to the review bucket and remembers it as last used', async () => {
    const store = usePullRequestInboxStore()
    await store.initialize()
    await store.selectBucket('reviewRequested')
    expect(mockCommands.listPullRequestInbox).toHaveBeenLastCalledWith(expect.objectContaining({ bucket: 'reviewRequested' }))
    expect(store.page?.bucket).toBe('reviewRequested')
    expect(store.counts.reviewRequested).toBe(2)
    expect(mockCommands.setPrInboxLastUsedFilter).toHaveBeenCalledWith(expect.objectContaining({ bucket: 'reviewRequested', updatedAt: PR_INBOX_SERVER_STAMPED_AT }))
  })

  it('clears filtered pages and shows the mapped toast when dashboard navigation cannot load the unfiltered inbox', async () => {
    const store = usePullRequestInboxStore()
    await store.selectBucket('reviewRequested')
    const filtered = textFilter('', 'next-git-gui', true)
    await store.applyFilter(filtered)
    expect(store.rows).toHaveLength(2)

    mockCommands.listPullRequestInbox.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Unfiltered page failed' },
    })
    await store.selectDashboardBucket('reviewRequested')

    expect(store.filter).toEqual({ query: null, includeDrafts: true })
    expect(store.page).toBeNull()
    expect(store.rows).toHaveLength(0)
    expect(store.error).toBe(PR_INBOX_COPY.operationFailed)
    expect(useToastStore().items.find((toast) => toast.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)?.message)
      .toBe(PR_INBOX_COPY.operationFailed)
    expect(useToastStore().items.find((toast) => toast.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)?.message)
      .not.toContain('Unfiltered page failed')
  })

  it('drops a duplicate row reported by two accounts for the same repository and number', async () => {
    const duplicate = inboxRow(1, { connectionId: 'github|account-2', providerAccountId: 'provider_account:2' })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [inboxRow(1), duplicate, inboxRow(3)])))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.page?.items).toHaveLength(2)
    expect(store.rows).toHaveLength(2)
    expect(store.rows.map((row) => row.connectionId)).toEqual(['github|account-1', 'github|account-1'])
  })

  it('counts an overlapping pull request once when a filter hides it from all buckets', async () => {
    const shared = inboxRow(1)
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested'; filter: { query: unknown } }) => {
      const filtered = request.filter.query !== null
      return ok({
        ...inboxPage(request.bucket, filtered ? [] : [shared]),
        authoredCount: filtered ? 0 : 1,
        reviewRequestedCount: filtered ? 0 : 1,
        allCount: filtered ? 0 : 1,
      })
    })
    const store = usePullRequestInboxStore()
    await store.selectDashboardBucket(null)
    await store.applyFilter(textFilter('absent', '', true))

    expect(store.rows).toHaveLength(0)
    expect(store.hiddenCount).toBe(1)
  })

  it('reports hidden rows from backend counts when all-bucket pages are truncated', async () => {
    const filter = textFilter('widget', '', true)
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested'; filter: { query: unknown } }) => {
      const filtered = request.filter.query !== null
      return ok({
        ...inboxPage(request.bucket, []),
        authoredCount: filtered ? 2 : 1_203,
        reviewRequestedCount: filtered ? 0 : 600,
        allCount: filtered ? 2 : 1_203,
        truncated: !filtered,
      })
    })
    const store = usePullRequestInboxStore()

    await store.selectDashboardBucket(null)
    await store.applyFilter(filter)

    expect(store.hiddenCount).toBe(1_201)
  })

  it('keeps matching repository ids, paths and numbers from separate providers and hosts', async () => {
    const github = inboxRow(1, { connectionId: 'github|https://github.com:443|account-1' })
    const gitlab = inboxRow(1, {
      connectionId: 'gitlab|https://gitlab.com:443|account-2', providerAccountId: 'provider_account:2',
      providerKind: 'gitLab', providerHost: 'gitlab.com',
    })
    const otherHost = inboxRow(1, {
      connectionId: 'github|https://github.example.com:443|account-3', providerAccountId: 'provider_account:3',
      providerHost: 'github.example.com',
    })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [github, gitlab, otherHost])))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.page?.items).toHaveLength(3)
    expect(store.rows.map(row => row.connectionId)).toEqual([
      github.connectionId, gitlab.connectionId, otherHost.connectionId,
    ])
  })

  it('opens both buckets when the dashboard shows all pull requests', async () => {
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok({ ...inboxPage(request.bucket, [inboxRow(1), inboxRow(2)]), authoredCount: 2, reviewRequestedCount: 2 }))
    const store = usePullRequestInboxStore()
    await store.selectBucket('reviewRequested')
    const before = mockCommands.listPullRequestInbox.mock.calls.length
    await store.selectDashboardBucket(null)
    expect(store.bucket).toBeNull()
    expect(mockCommands.listPullRequestInbox.mock.calls.slice(before).map(([request]) => request.bucket))
      .toEqual(['authored', 'reviewRequested'])
    expect(store.rows).toHaveLength(2)
    expect(store.counts).toEqual({ authored: 2, reviewRequested: 2 })
    expect(store.restored).toBe(true)
    await store.initialize()
    expect(store.bucket).toBeNull()
    expect(mockCommands.getPrInboxLastUsedFilter).toHaveBeenCalledTimes(0)
  })

  it('reports one reconnect row per restored but disconnected account', async () => {
    const accounts: PrInboxPage['accounts'] = [
      { connectionId: 'github|stale', providerAccountId: null, bucket: 'authored', state: { kind: 'reconnectRequired' }, lastCompleteAt: null, teamMembership: null },
      { connectionId: 'github|stale', providerAccountId: null, bucket: 'reviewRequested', state: { kind: 'reconnectRequired' }, lastCompleteAt: null, teamMembership: null },
      { connectionId: 'gitlab|stale', providerAccountId: null, bucket: null, state: { kind: 'reconnectRequired' }, lastCompleteAt: null, teamMembership: null },
      { connectionId: 'github|account-1', providerAccountId: 'provider_account:1', bucket: 'authored', state: { kind: 'failed', reason: 'rateLimited' }, lastCompleteAt: 1, teamMembership: null },
    ]
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [inboxRow(1)], accounts)))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.accountStatuses).toHaveLength(4)
    expect(useMessagesStore().items.filter(message => message.text === PR_INBOX_COPY.reconnect)).toHaveLength(3)
    expect(store.failedAccounts).toHaveLength(1)
  })

  it('retains reconnect guidance while the account is waiting for keychain approval', async () => {
    const connectionId = 'github|pending'
    const status = inboxAccountStatus({ connectionId, bucket: null, state: { kind: 'reconnectRequired' } })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [status])))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(useMessagesStore().items.some(message => message.text === PR_INBOX_COPY.reconnect)).toBe(true)
    expect(useToastStore().items.some(toast => toast.message === PR_INBOX_COPY.reconnect)).toBe(true)

    useProvidersStore().transitionAccount(connectionId, { kind: 'credentialPending', account: {
      connectionId, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, detail: CREDENTIAL_STORE_COPY.unavailable, canDisconnect: true,
    } })
    await store.load()

    expect(useMessagesStore().items.some(message => message.text === PR_INBOX_COPY.reconnect)).toBe(true)
    expect(useToastStore().items.some(toast => toast.message === PR_INBOX_COPY.reconnect)).toBe(true)
    expect(useMessagesStore().items.some(message => message.text === CREDENTIAL_STORE_COPY.unavailable)).toBe(false)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: connectionId }])
  })

  it('retains the account failure entry when the provider account transitions to pending credentials', async () => {
    const connectionId = 'github|transition-pending'
    const failureKey = prInboxAccountFailureMessageKey(connectionId, 'authored')
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [inboxAccountStatus({ connectionId, bucket: request.bucket,
        state: { kind: 'failed', reason: 'authentication' } })])))
    await usePullRequestInboxStore().loadDashboard()
    expect(useMessagesStore().items.filter(item => item.key === failureKey)).toHaveLength(1)

    useProvidersStore().transitionAccount(connectionId, { kind: 'credentialPending', account: {
      connectionId, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, detail: CREDENTIAL_STORE_COPY.unavailable, canDisconnect: true,
    } })

    expect(useMessagesStore().items.filter(item => item.key === failureKey)).toHaveLength(1)
    expect(useToastStore().items.filter(toast => toast.key === failureKey)).toHaveLength(1)
  })

  it('keeps a typed pending credential out of reconnect account results', async () => {
    const status = inboxAccountStatus({ bucket: null, state: { kind: 'credentialPending' } })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [status])))
    const store = usePullRequestInboxStore()

    await store.load()

    expect(store.accountStatuses).toHaveLength(1)
    expect(useMessagesStore().items.some(message => message.text === PR_INBOX_COPY.reconnect)).toBe(false)
  })

  it('keeps incomplete account status scoped to the selected bucket', async () => {
    const accounts: PrInboxPage['accounts'] = [
      { connectionId: 'github|account-1', providerAccountId: 'provider_account:1', bucket: 'authored', state: { kind: 'failed', reason: 'offline' }, lastCompleteAt: null, teamMembership: null },
      { connectionId: 'github|account-1', providerAccountId: 'provider_account:1', bucket: 'reviewRequested', state: { kind: 'neverSynced' }, lastCompleteAt: null, teamMembership: null },
    ]
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], accounts)))
    const store = usePullRequestInboxStore()

    await store.load()
    expect(store.failedAccounts).toHaveLength(1)
    expect(store.neverSyncedAccounts).toHaveLength(0)
    await store.selectBucket('reviewRequested')
    expect(store.failedAccounts).toHaveLength(0)
    expect(store.neverSyncedAccounts).toHaveLength(1)
  })

  it('saves the active filter and restores it as last used on the next launch', async () => {
    const store = usePullRequestInboxStore()
    await store.initialize()
    const filter = textFilter('fix', 'widgets', false)
    await store.applyFilter(filter)
    const saved = { ...savedFilter('saved-1', 0), name: 'Fixes', filter }
    mockCommands.upsertSavedPrInboxFilter.mockResolvedValue(ok(saved))
    await store.saveFilter('  Fixes  ')
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenCalledWith({ id: null, name: 'Fixes', filter, sortOrder: 0 })
    expect(store.savedFilters).toHaveLength(1)
    expect(store.savedFilterId).toBe('saved-1')
    const remembered = mockCommands.setPrInboxLastUsedFilter.mock.calls.at(-1)?.[0]
    expect(remembered).toEqual({ bucket: 'authored', filter, savedFilterId: 'saved-1', updatedAt: PR_INBOX_SERVER_STAMPED_AT })

    setActivePinia(createPinia())
    mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok({ ...remembered, updatedAt: 9 }))
    mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [saved], rejected: [], limit: 50, truncated: false }))
    const relaunched = usePullRequestInboxStore()
    await relaunched.initialize()
    expect(relaunched.filter).toEqual(filter)
    expect(relaunched.savedFilterId).toBe('saved-1')
    expect(relaunched.filterDraft).toEqual({ operator: 'and', clauses: [{ field: 'titleContains', value: 'fix', negated: false }, { field: 'repoPattern', value: 'widgets', negated: false }] })
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith({ bucket: 'authored', filter, limit: PR_INBOX_LIST_LIMIT, providerAccountId: null, connectionId: null })
  })

  it('restores an unsaved last-used filter and drops a saved id that no longer exists', async () => {
    const filter = textFilter('draft', '', true)
    mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok({ bucket: 'reviewRequested', filter, savedFilterId: 'gone', updatedAt: 3 }))
    const store = usePullRequestInboxStore()
    await store.initialize()
    expect(store.bucket).toBe('reviewRequested')
    expect(store.filter).toEqual(filter)
    expect(store.savedFilterId).toBeNull()
  })

  it('appends a new saved filter after the highest existing sort order', async () => {
    mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [savedFilter('a', 0), savedFilter('b', 4)], rejected: [{ id: 'bad', name: 'Bad', sortOrder: 1, origin: 'custom', reason: { kind: 'undecodable', detail: 'corrupt' } }], limit: 50, truncated: false }))
    const store = usePullRequestInboxStore()
    await store.initialize()
    expect(useMessagesStore().items.find(message => message.key === 'pr-inbox-rejected-filters')?.text).toBe(PR_INBOX_COPY.rejectedFilters(1))
    mockCommands.upsertSavedPrInboxFilter.mockResolvedValue(ok(savedFilter('c', 5)))
    await store.saveFilter('Third')
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenCalledWith(expect.objectContaining({ id: null, sortOrder: 5 }))
    expect(store.savedFilters.map((entry) => entry.id)).toEqual(['a', 'b', 'c'])
  })

  it('opens a row through the existing review-tab flow', async () => {
    const store = usePullRequestInboxStore()
    await store.load()
    const workspace = useWorkspaceStore()
    const openReviewTab = vi.spyOn(workspace, 'openReviewTab')
    const row = store.rows.at(1)
    if (row === undefined) throw new Error('Expected a second inbox row')
    store.openRow(row)
    expect(openReviewTab).toHaveBeenCalledTimes(1)
    expect(openReviewTab).toHaveBeenCalledWith(
      { connectionId: 'github|account-1', remoteId: 'remote-repository-1', fullPath: 'acme/widgets', number: 2 }, '#2 Change 2',
    )
    expect(useShellStore().activeView).toBe('review')
  })

  it('discards a stale page that resolves after a newer load', async () => {
    let resolveOlder!: (value: unknown) => void
    mockCommands.listPullRequestInbox.mockImplementationOnce(() => new Promise((resolve) => { resolveOlder = resolve }))
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [inboxRow(7)])))
    const store = usePullRequestInboxStore()
    const older = store.load()
    await store.load()
    resolveOlder(ok(inboxPage('authored', [inboxRow(1), inboxRow(2), inboxRow(3)])))
    await older
    expect(store.rows.map((row) => row.pullRequest.number)).toEqual([7])
    expect(store.loading).toBe(false)
  })

  it('rejects a malformed provider row instead of rendering it', async () => {
    const malformed = { ...inboxPage('authored', [inboxRow(1)]), items: [{ ...inboxRow(1), repositoryFullPath: 7 }] }
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(malformed))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.rows).toHaveLength(0)
    expect(store.error).toBe(PR_INBOX_COPY.invalidPayload)
  })

  it('treats a filter with conditions outside the inbox clause fields as not editable', () => {
    expect(prInboxDraftFromFilter({ query: { assignee: 'ada' }, includeDrafts: true })).toBeNull()
    expect(prInboxDraftFromFilter({ query: { not: { and: [{ titleContains: 'a' }, { titleContains: 'b' }] } }, includeDrafts: true })).toBeNull()
    expect(prInboxDraftFromFilter({ query: null, includeDrafts: true })).toEqual({ operator: 'and', clauses: [] })
  })

  it('migrates a legacy title and repository substring filter into builder clauses and back', () => {
    const legacy = { query: { and: [{ titleContains: 'a' }, { repoPattern: 'b' }] }, includeDrafts: false }
    const draft = prInboxDraftFromFilter(legacy)
    expect(draft?.clauses.map(clause => [clause.field, clause.value])).toEqual([['titleContains', 'a'], ['repoPattern', 'b']])
    expect(draft === null ? null : prInboxFilterFromDraft(draft, false)).toEqual(legacy)
    expect(textFilter('a', 'b', false)).toEqual(legacy)
  })

  it('builds an OR over repository ids and drops incomplete clauses', () => {
    const draft = { operator: 'and' as const, clauses: [
      { field: 'repositories' as const, value: '', values: ['repo-a', 'repo-b'] },
      { field: 'author' as const, value: '  ' },
    ] }
    const filter = prInboxFilterFromDraft(draft, true)
    expect(filter).toEqual({ query: { or: [{ repoIdEquals: 'repo-a' }, { repoIdEquals: 'repo-b' }] }, includeDrafts: true })
    expect(prInboxDraftFromFilter(filter)?.clauses).toEqual([{ field: 'repositories', value: '', values: ['repo-a', 'repo-b'], negated: false }])
  })

  it('lists known repositories by name from loaded rows', async () => {
    const rows = [
      inboxRow(1, { repositoryFullPath: 'zeta/zed' }, 'One'),
      inboxRow(2, { repositoryFullPath: 'acme/alpha' }, 'Two'),
    ].map((row, index) => ({ ...row, pullRequest: { ...row.pullRequest, providerRepositoryId: `repo-${index}` } }))
    expect(rows.length).toBe(2)
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', rows)))
    const store = usePullRequestInboxStore()
    await store.load()
    expect(store.repositoryOptions).toEqual([{ id: 'repo-1', label: 'acme/alpha' }, { id: 'repo-0', label: 'zeta/zed' }])
  })

  it('maps every named credential cause to its copy and recovery action when the inbox load fails', async () => {
    const causes = CREDENTIAL_CAUSE_KINDS.map(kind => CREDENTIAL_CAUSES[kind])
    expect(causes.length).toBeGreaterThanOrEqual(4)
    expect(causes.map(cause => cause.code)).toEqual(expect.arrayContaining(['credential_store_service_missing', 'credential_store_unrecognised']))
    for (const cause of causes) {
      setActivePinia(createPinia())
      mockCommands.listPullRequestInbox.mockResolvedValue({ status: 'error', error: { code: cause.code, message: 'backend detail' } })
      const store = usePullRequestInboxStore()
      await store.applyFilter(textFilter('widget', '', true))
      const failure = useMessagesStore().items.filter(item => item.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)
      expect(failure).toHaveLength(1)
      expect(failure[0]?.text).toBe(cause.text)
      expect(failure[0]?.action?.label).toBe(cause.label)
      expect(store.error).toBe(cause.text)
      expect(store.errorCode).toBe(cause.code)
    }
  })
})
