import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import type { Pinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'

import { usePullRequestInboxAutoRefresh } from '@/composables/usePullRequestInboxAutoRefresh'
import { PR_INBOX_CHANGED_EVENT, PR_INBOX_COPY, PR_INBOX_POLL } from '@/constants/pullRequestInbox'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useMessagesStore } from '@/stores/messages'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useToastStore } from '@/stores/toasts'
import { inboxAccountStatus, inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'

type ChangedHandler = (event: { payload: unknown }) => void

const tauri = vi.hoisted(() => ({
  isTauri: vi.fn(),
  listen: vi.fn(),
  unlisten: vi.fn(),
}))
const mockCommands = vi.hoisted(() => ({
  pollPullRequestInbox: vi.fn(),
  listPullRequestInbox: vi.fn(),
  rankPullRequestInbox: vi.fn(),
}))
const dashboardApi = vi.hoisted(() => ({ listCachedPullRequests: vi.fn(), syncPullRequests: vi.fn() }))

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({ ...(await importOriginal<typeof import('@tauri-apps/api/core')>()), isTauri: tauri.isTauri }))
vi.mock('@tauri-apps/api/event', async (importOriginal) => ({ ...(await importOriginal<typeof import('@tauri-apps/api/event')>()), listen: tauri.listen }))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands), PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }
})
vi.mock('@/api/pullRequests', () => ({ PullRequestApiError: class PullRequestApiError extends Error {}, ...dashboardApi }))

const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const SECONDS_ABOVE_FLOOR = 120
const SECONDS_BELOW_FLOOR = 5
const CONNECTION_ID = 'github|account-1'
const OTHER_CONNECTION_ID = 'github|account-2'
const REMOTE_ID = '42'
const CHANGED_REPOSITORY = { connectionId: CONNECTION_ID, remoteId: REMOTE_ID }
function pollOutcome(changed: boolean, nextPollAfterSeconds: number) {
  return ok({ changed, nextPollAfterSeconds,
    accountPollIntervals: [{ connectionId: CONNECTION_ID, seconds: nextPollAfterSeconds }],
    changedConnectionIds: changed ? [CONNECTION_ID] : [],
    changedRepositories: [] })
}
let wrapper: VueWrapper | undefined
let visibility: 'visible' | 'hidden'
let changedHandler: ChangedHandler | undefined

beforeEach(() => {
  vi.useFakeTimers()
  visibility = 'visible'
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility)
  tauri.isTauri.mockReset().mockReturnValue(false)
  tauri.unlisten.mockReset()
  changedHandler = undefined
  tauri.listen.mockReset().mockImplementation(async (_name: string, handler: ChangedHandler) => {
    changedHandler = handler
    return tauri.unlisten
  })
  mockCommands.pollPullRequestInbox.mockReset().mockResolvedValue(pollOutcome(false, PR_INBOX_POLL.floorMs / MILLISECONDS_PER_SECOND))
  mockCommands.listPullRequestInbox.mockReset()
  mockCommands.rankPullRequestInbox.mockReset()
  dashboardApi.listCachedPullRequests.mockReset().mockResolvedValue({
    items: [], page: 0, limit: 50, returned: 0, truncated: false,
    freshness: { kind: 'fresh', fetchedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND) },
    providerAccountId: 'account-1', needsFactRefresh: false,
  })
  dashboardApi.syncPullRequests.mockReset().mockResolvedValue({ kind: 'unsupported' })
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks(); vi.useRealTimers() })

async function setup(pinia = createPinia()) {
  const store = usePullRequestInboxStore(pinia)
  const load = vi.spyOn(store, 'load').mockResolvedValue(undefined)
  wrapper = mountAgain(pinia)
  await flushPromises()
  await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
  return { store, load, pinia }
}

function mountAgain(pinia: Pinia): VueWrapper {
  return mount(defineComponent({ setup() { usePullRequestInboxAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
}

function setVisibility(next: 'visible' | 'hidden'): void {
  visibility = next
  document.dispatchEvent(new Event('visibilitychange'))
}

function emitChanged(payload: unknown): void {
  const handler = changedHandler
  if (handler === undefined) throw new Error('Expected the pr-inbox-changed listener to be registered')
  handler({ payload })
}

describe('pull request inbox auto refresh', () => {
  it('retains the NGG-336 polling ticket pointer', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/composables/usePullRequestInboxAutoRefresh.ts'), 'utf8')
    expect(source).toMatch(/\/\/ see NGG-336/)
  })

  it('polls once on first mount and then waits the sixty second floor', async () => {
    await setup()
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs - 1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('waits the provider interval when it exceeds the floor', async () => {
    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(false, SECONDS_ABOVE_FLOOR))
    const { store, pinia } = await setup()
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(store.pollIntervalMs).toBe(SECONDS_ABOVE_FLOOR * MILLISECONDS_PER_SECOND)
    expect(usePullRequestDashboardStore(pinia).pollIntervalMs(CONNECTION_ID)).toBe(store.pollIntervalMs)
    await vi.advanceTimersByTimeAsync(SECONDS_ABOVE_FLOOR * MILLISECONDS_PER_SECOND - 1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('uses the selected repository account interval instead of the earliest account poll', async () => {
    const otherConnectionId = 'github|account-2'
    const otherIntervalSeconds = 3_600
    mockCommands.pollPullRequestInbox.mockResolvedValue(ok({
      changed: false, nextPollAfterSeconds: PR_INBOX_POLL.floorMs / MILLISECONDS_PER_SECOND,
      accountPollIntervals: [
        { connectionId: CONNECTION_ID, seconds: PR_INBOX_POLL.floorMs / MILLISECONDS_PER_SECOND },
        { connectionId: otherConnectionId, seconds: otherIntervalSeconds },
      ], changedConnectionIds: [], changedRepositories: [],
    }))
    const { pinia } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    dashboard.setRepository({ connectionId: otherConnectionId, remoteId: REMOTE_ID, fullPath: 'group/project',
      webUrl: 'https://github.com/group/project', canWrite: true })
    await flushPromises()

    expect(dashboard.pollIntervalMs(otherConnectionId)).toBe(otherIntervalSeconds * MILLISECONDS_PER_SECOND)
    const fetchedAt = dashboard.freshness?.kind === 'fresh' ? dashboard.freshness.fetchedAt : null
    expect(fetchedAt).not.toBeNull()
    expect(dashboard.nextAutomaticSyncAt()).toBe(fetchedAt! * MILLISECONDS_PER_SECOND
      + otherIntervalSeconds * MILLISECONDS_PER_SECOND)
  })

  it('clamps a provider interval below the floor to sixty seconds', async () => {
    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(false, SECONDS_BELOW_FLOOR))
    await setup()
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(SECONDS_BELOW_FLOOR * MILLISECONDS_PER_SECOND)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('does not poll again when the view remounts inside the backend interval', async () => {
    const { pinia } = await setup()
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    for (let remount = 0; remount < 3; remount += 1) {
      wrapper?.unmount()
      wrapper = mountAgain(pinia)
      await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs / 4)
    }
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs / 4)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('resumes on the remaining interval after a short hide instead of polling immediately', async () => {
    await setup()
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    setVisibility('hidden')
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs / 2)
    setVisibility('visible')
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs / 2 - 1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('polls nothing while hidden and polls once when an overdue window becomes visible', async () => {
    await setup()
    setVisibility('hidden')
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.backoffMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    for (let toggle = 0; toggle < 5; toggle += 1) {
      setVisibility('visible')
      await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
      setVisibility('hidden')
      setVisibility('visible')
    }
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs - 1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('never runs a second poll while one is in flight across rapid visibility toggles', async () => {
    const release: Array<(value: unknown) => void> = []
    mockCommands.pollPullRequestInbox.mockImplementationOnce(() => new Promise((resolve) => { release.push(resolve) }))
    await setup()
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    for (let toggle = 0; toggle < 5; toggle += 1) {
      setVisibility('hidden')
      setVisibility('visible')
      await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    }
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(release).toHaveLength(1)
    release[0]?.(pollOutcome(false, SECONDS_BELOW_FLOOR))
    await flushPromises()
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.minimumDelayMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
    for (let toggle = 0; toggle < 5; toggle += 1) {
      setVisibility('hidden')
      setVisibility('visible')
    }
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs - 1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })

  it('reloads on changed polls and on a distinct changed event while listening', async () => {
    tauri.isTauri.mockReturnValue(true)
    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(true, SECONDS_ABOVE_FLOOR))
    const { load, store } = await setup()
    expect(tauri.listen).toHaveBeenCalledWith(PR_INBOX_CHANGED_EVENT, expect.any(Function))
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(1)
    emitChanged({ connectionIds: [OTHER_CONNECTION_ID], repositories: [] })
    expect(load).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(SECONDS_ABOVE_FLOOR * MILLISECONDS_PER_SECOND)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(3)
    emitChanged({ connectionIds: [7], repositories: [] })
    expect(load).toHaveBeenCalledTimes(3)
    expect(store.error).toBe(PR_INBOX_COPY.invalidPayload)
  })

  it('serializes inbox change reloads and coalesces a burst into one follow-up', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { load } = await setup()
    const releases: Array<() => void> = []
    load.mockClear()
    load.mockImplementation(() => new Promise<void>((resolve) => { releases.push(resolve) }))

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })

    expect(load).toHaveBeenCalledTimes(1)
    releases[0]?.()
    await flushPromises()
    expect(load).toHaveBeenCalledTimes(2)
    releases[1]?.()
    await flushPromises()
    expect(load).toHaveBeenCalledTimes(2)
  })

  it('reloads distinct account-only events during one poll', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { load } = await setup()
    let finishPoll!: (value: unknown) => void
    mockCommands.pollPullRequestInbox.mockImplementationOnce(() => new Promise((resolve) => { finishPoll = resolve }))
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    await flushPromises()
    emitChanged({ connectionIds: [OTHER_CONNECTION_ID], repositories: [] })
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(2)
    finishPoll(pollOutcome(false, SECONDS_ABOVE_FLOOR))
    await flushPromises()
  })

  it('runs the coalesced reload after an earlier reload fails', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { load } = await setup()
    let rejectFirst!: (reason: Error) => void
    load.mockClear()
    load.mockImplementationOnce(() => new Promise<void>((_resolve, reject) => { rejectFirst = reject }))
    load.mockResolvedValue(undefined)

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    expect(load).toHaveBeenCalledTimes(1)
    rejectFirst(new Error('temporary reload failure'))
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(2)
  })

  it('reloads after a changed poll when the registered event was missed', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { load } = await setup()
    expect(tauri.listen).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)

    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(true, SECONDS_ABOVE_FLOOR))
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(load).toHaveBeenCalledTimes(1)
  })

  it('reloads and syncs once when a poll emits its changed event before returning', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { pinia, load } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    dashboard.setRepository({ connectionId: CONNECTION_ID, remoteId: REMOTE_ID, fullPath: 'group/project',
      webUrl: 'https://github.com/group/project', canWrite: true })
    await flushPromises()
    load.mockClear()
    mockCommands.pollPullRequestInbox.mockImplementationOnce(async () => {
      emitChanged({ connectionIds: [CONNECTION_ID], repositories: [CHANGED_REPOSITORY] })
      return ok({ ...pollOutcome(true, SECONDS_ABOVE_FLOOR).data, changedRepositories: [CHANGED_REPOSITORY] })
    })

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(1)
    expect(dashboardApi.syncPullRequests).toHaveBeenCalledTimes(1)
  })

  it('reloads an account-only change once when its event arrives before the poll result', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { pinia, load } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    const views = useSavedPrViewsStore(pinia)
    views.providerAccountId = 'account-1'
    dashboard.activeView = { accountId: 'account-1', filter: { state: 'open' } }
    const reload = vi.spyOn(dashboard, 'reload').mockResolvedValue(undefined)
    const refreshMatchCounts = vi.spyOn(views, 'refreshMatchCounts').mockResolvedValue(undefined)
    mockCommands.pollPullRequestInbox.mockImplementationOnce(async () => {
      emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
      return pollOutcome(true, SECONDS_ABOVE_FLOOR)
    })

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(1)
    expect(reload).toHaveBeenCalledTimes(1)
    expect(refreshMatchCounts).toHaveBeenCalledTimes(1)
  })

  it('drops a delayed event for a changed poll outcome already reloaded', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { pinia, load } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    dashboard.setRepository({ connectionId: CONNECTION_ID, remoteId: REMOTE_ID, fullPath: 'group/project',
      webUrl: 'https://github.com/group/project', canWrite: true })
    await flushPromises()
    load.mockClear()
    mockCommands.pollPullRequestInbox.mockResolvedValueOnce(ok({
      ...pollOutcome(true, SECONDS_ABOVE_FLOOR).data, changedRepositories: [CHANGED_REPOSITORY],
    }))

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    await flushPromises()
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [{ connectionId: CONNECTION_ID, remoteId: 'other' }] })
    await flushPromises()
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [CHANGED_REPOSITORY] })
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(2)
    expect(dashboardApi.syncPullRequests).toHaveBeenCalledTimes(1)
  })

  it('reloads an account-only change once when its event arrives after the poll result', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { load } = await setup()
    mockCommands.pollPullRequestInbox.mockResolvedValueOnce(pollOutcome(true, SECONDS_ABOVE_FLOOR))

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(1)
  })

  it('reloads the selected view and its match count when an inbox change arrives', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { pinia, load } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    const views = useSavedPrViewsStore(pinia)
    views.providerAccountId = 'account-1'
    dashboard.activeView = { accountId: 'account-1', filter: { state: 'open' } }
    const reload = vi.spyOn(dashboard, 'reload').mockResolvedValue(undefined)
    const refreshMatchCounts = vi.spyOn(views, 'refreshMatchCounts').mockResolvedValue(undefined)

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [] })

    expect(load).toHaveBeenCalledTimes(1)
    expect(reload).toHaveBeenCalledTimes(1)
    expect(refreshMatchCounts).toHaveBeenCalledTimes(1)
  })

  it('syncs a matching inbox repository change despite unchanged PR sync freshness', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { pinia } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    dashboard.setRepository({ connectionId: CONNECTION_ID, remoteId: REMOTE_ID, fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true })
    await flushPromises()
    expect(dashboard.loadState).toBe('ready')

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [{ connectionId: CONNECTION_ID, remoteId: 'other' }] })
    await flushPromises()
    expect(dashboardApi.syncPullRequests).toHaveBeenCalledTimes(0)

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [CHANGED_REPOSITORY] })
    await flushPromises()
    expect(dashboardApi.syncPullRequests).toHaveBeenCalledTimes(1)
  })

  it('preserves a matching inbox change while the repository list is loading', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { pinia } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    dashboard.setRepository({ connectionId: CONNECTION_ID, remoteId: REMOTE_ID, fullPath: 'group/project',
      webUrl: 'https://github.com/group/project', canWrite: true })
    await flushPromises()
    dashboard.loadState = 'loading'

    emitChanged({ connectionIds: [CONNECTION_ID], repositories: [CHANGED_REPOSITORY] })
    await flushPromises()

    expect(dashboardApi.syncPullRequests).toHaveBeenCalledTimes(1)
  })

  it('syncs the matching repository from a changed poll without an event listener', async () => {
    const { pinia } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    dashboard.setRepository({ connectionId: CONNECTION_ID, remoteId: REMOTE_ID, fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true })
    await flushPromises()
    mockCommands.pollPullRequestInbox.mockResolvedValue(ok({
      ...pollOutcome(true, SECONDS_ABOVE_FLOOR).data,
      changedRepositories: [CHANGED_REPOSITORY],
    }))
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(dashboardApi.syncPullRequests).toHaveBeenCalledTimes(1)
  })

  it('reloads the selected view and count when a changed poll has no event listener', async () => {
    const { pinia, load } = await setup()
    const dashboard = usePullRequestDashboardStore(pinia)
    const views = useSavedPrViewsStore(pinia)
    views.providerAccountId = 'account-1'
    dashboard.activeView = { accountId: 'account-1', filter: { state: 'open' } }
    const reload = vi.spyOn(dashboard, 'reload').mockResolvedValue(undefined)
    const refreshMatchCounts = vi.spyOn(views, 'refreshMatchCounts').mockResolvedValue(undefined)
    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(true, SECONDS_BELOW_FLOOR))

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(load).toHaveBeenCalledTimes(1)
    expect(reload).toHaveBeenCalledTimes(1)
    expect(refreshMatchCounts).toHaveBeenCalledTimes(1)
  })

  it('shows a failed provider account after an unchanged poll without replacing its cached rows', async () => {
    const { store, load } = await setup()
    load.mockRestore()
    const row = inboxRow(1)
    const complete = inboxAccountStatus({ state: { kind: 'complete' } })
    const failed = inboxAccountStatus({ state: { kind: 'failed', reason: 'authentication' } })
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [row], [complete])))
      .mockResolvedValueOnce(ok(inboxPage('authored', [row], [failed])))
      .mockResolvedValueOnce(ok(inboxPage('authored', [], [failed])))
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      policyVersion: 1, evaluatedAt: 1, rows: [], accounts: [], truncated: false,
    }))
    await store.load()
    expect(store.accountStatuses[0]?.state.kind).toBe('complete')
    expect(store.rows).toHaveLength(1)

    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(false, SECONDS_BELOW_FLOOR))
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(3)
    expect(mockCommands.listPullRequestInbox).toHaveBeenLastCalledWith(expect.objectContaining({
      providerAccountId: complete.providerAccountId, connectionId: null,
    }))
    expect(store.failedAccounts).toEqual([failed])
    expect(store.rows).toEqual([row])
    const accountFailures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-account'
      && item.severity === 'error')
    expect(accountFailures).toHaveLength(1)
    expect(accountFailures[0]?.count).toBe(1)
  })

  it('publishes one retryable discovery failure on a quiet poll with no known account statuses', async () => {
    const { store, load } = await setup()
    load.mockRestore()
    store.bucket = null
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [])))
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      policyVersion: 1, evaluatedAt: 1, rows: [], accounts: [], truncated: false,
    }))
    await store.load()
    expect(store.pages.authored).not.toBeNull()
    expect(store.pages.reviewRequested).not.toBeNull()
    expect(store.accountStatuses).toHaveLength(0)
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Discovery unavailable' },
    })
    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(false, SECONDS_BELOW_FLOOR))

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(failures[0]?.action?.label).toBe(PR_INBOX_COPY.refresh)
    expect(store.statusRefreshError).toBe(PR_INBOX_COPY.operationFailed)
    expect(useToastStore().items.filter(item => item.key === failures[0]?.key)).toHaveLength(0)

    mockCommands.listPullRequestInbox.mockClear().mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [])))
    if (failures[0] === undefined) throw new Error('Expected discovery failure')
    await messages.act(failures[0].id)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(messages.items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
    expect(store.statusRefreshError).toBeNull()
  })

  it('retries only the account whose live poll status request failed', async () => {
    const { store, load } = await setup()
    load.mockRestore()
    const first = inboxAccountStatus({ state: { kind: 'complete' } })
    const second = inboxAccountStatus({ connectionId: OTHER_CONNECTION_ID,
      providerAccountId: 'provider_account:2', state: { kind: 'complete' } })
    const row = inboxRow(1)
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [row], [first, second])))
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      policyVersion: 1, evaluatedAt: 1, rows: [], accounts: [], truncated: false,
    }))
    await store.load()
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { providerAccountId: string | null }) => {
      if (request.providerAccountId === null) return ok(inboxPage('authored', [], [first, second]))
      if (request.providerAccountId === first.providerAccountId) {
        return { status: 'error', error: { code: 'provider', message: 'Account one unavailable' } }
      }
      return ok(inboxPage('authored', [], [second]))
    })

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(mockCommands.listPullRequestInbox.mock.calls.slice(1).map(([request]) => request.providerAccountId))
      .toEqual([null, first.providerAccountId, second.providerAccountId])
    const failures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.failure?.provider).toBe(first.providerAccountId)
    expect(store.rows).toEqual([row])
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    const repeated = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(repeated).toHaveLength(2)
    expect(repeated[0]?.id).toBe(failures[0]?.id)
    expect(repeated[1]?.id).not.toBe(failures[0]?.id)
    expect(repeated.map(item => item.count)).toEqual([1, 1])
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue(ok(inboxPage('authored', [], [first])))
    await useMessagesStore().act(repeated[1]!.id)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith(expect.objectContaining({
      providerAccountId: first.providerAccountId, connectionId: null,
    }))
    expect(store.accountStatuses).toHaveLength(2)
    expect(store.rows).toEqual([row])
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
  })

  it('keeps account retries scoped when live poll discovery fails', async () => {
    const { store, load } = await setup()
    load.mockRestore()
    const first = inboxAccountStatus({ state: { kind: 'complete' } })
    const second = inboxAccountStatus({ connectionId: OTHER_CONNECTION_ID,
      providerAccountId: 'provider_account:2', state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [inboxRow(1)], [first, second])))
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      policyVersion: 1, evaluatedAt: 1, rows: [], accounts: [], truncated: false,
    }))
    await store.load()
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { providerAccountId: string | null }) => {
      if (request.providerAccountId === null || request.providerAccountId === first.providerAccountId) {
        return { status: 'error', error: { code: 'provider', message: 'Status unavailable' } }
      }
      return ok(inboxPage('authored', [], [second]))
    })

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(4)
    expect(mockCommands.listPullRequestInbox.mock.calls.slice(1).map(([request]) => request.providerAccountId))
      .toEqual([null, first.providerAccountId, second.providerAccountId])
    const failures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.failure?.provider).toBe(first.providerAccountId)
    expect(failures[0]?.count).toBe(1)
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue(ok(inboxPage('authored', [], [first])))
    await useMessagesStore().act(failures[0]!.id)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith(expect.objectContaining({
      providerAccountId: first.providerAccountId, connectionId: null,
    }))
    expect(store.accountStatuses).toHaveLength(2)
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
    expect(store.statusRefreshError).toBeNull()
  })

  it('drops a disconnected account on quiet polls without repeating a scoped failure', async () => {
    const { store, load } = await setup()
    load.mockRestore()
    const row = inboxRow(1)
    const account = inboxAccountStatus({ state: { kind: 'failed', reason: 'authentication' } })
    mockCommands.listPullRequestInbox.mockResolvedValueOnce(ok(inboxPage('authored', [row], [account])))
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      policyVersion: 1, evaluatedAt: 1, rows: [], accounts: [], truncated: false,
    }))
    await store.load()
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { providerAccountId: string | null }) =>
      request.providerAccountId === null
        ? ok(inboxPage('authored', [], []))
        : { status: 'error', error: { code: 'validation', message: 'Account disconnected' } })
    mockCommands.pollPullRequestInbox.mockResolvedValue(pollOutcome(false, SECONDS_BELOW_FLOOR))

    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(3)
    expect(mockCommands.listPullRequestInbox.mock.calls.slice(1).map(([request]) => request.providerAccountId))
      .toEqual([null, null])
    expect(store.accountStatuses).toHaveLength(0)
    expect(store.rows).toEqual([row])
    expect(store.statusRefreshError).toBeNull()
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-account')).toHaveLength(0)
  })

  it('refreshes account status without reloading the inbox or dashboard for a quiet sweep', async () => {
    tauri.isTauri.mockReturnValue(true)
    const { load, pinia, store } = await setup()
    const refreshAccountStatuses = vi.spyOn(store, 'refreshAccountStatuses')
    const dashboard = usePullRequestDashboardStore(pinia)
    const reload = vi.spyOn(dashboard, 'reload').mockResolvedValue(undefined)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.floorMs)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(refreshAccountStatuses).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(reload).toHaveBeenCalledTimes(0)
  })

  it('stops polling and unlistens on unmount', async () => {
    tauri.isTauri.mockReturnValue(true)
    await setup()
    expect(tauri.listen).toHaveBeenCalledTimes(1)
    const polls = mockCommands.pollPullRequestInbox.mock.calls.length
    expect(polls).toBe(1)
    wrapper?.unmount()
    wrapper = undefined
    expect(tauri.unlisten).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.backoffMs * 2)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(polls)
  })

  it('reports a failed poll and backs off before retrying', async () => {
    mockCommands.pollPullRequestInbox.mockRejectedValueOnce(new Error('offline'))
    const { store } = await setup()
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(store.error).toBe(PR_INBOX_COPY.pollFailed)
    await vi.advanceTimersByTimeAsync(PR_INBOX_POLL.backoffMs - 1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(mockCommands.pollPullRequestInbox).toHaveBeenCalledTimes(2)
  })
})
