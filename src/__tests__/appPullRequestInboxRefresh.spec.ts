import { flushPromises, mount, shallowMount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { expect, it, vi } from 'vitest'

import App from '@/App.vue'
import GcRepoCard from '@/components/molecules/GcRepoCard.vue'
import GcRecentRepositories from '@/components/organisms/GcRecentRepositories.vue'
import GcAppShell from '@/components/templates/GcAppShell.vue'
import { ADVISORY_CORPUS_ERROR_EVENT, ADVISORY_CORPUS_STATUS_EVENT } from '@/constants/dependencyInsights'
import { PR_INBOX_CHANGED_EVENT, PR_INBOX_POLL } from '@/constants/pullRequestInbox'
import { PROVIDER_ACCOUNTS_RESTORED_EVENT } from '@/constants/providers'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import { restoreSession } from '@/composables/useSessionPersistence'
import { WINDOW_CHROME_COPY } from '@/constants/windowChrome'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_COPY } from '@/constants/copy'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useProvidersStore } from '@/stores/providers'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useShellStore } from '@/stores/shell'
import { useMessagesStore } from '@/stores/messages'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useSettingsStore } from '@/stores/settings'
import { inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import { customView, matchPreview } from '@/tests/support/savedPrViewFixtures'

const event = vi.hoisted(() => ({ listen: vi.fn(), unlisten: vi.fn(), changed: null as null | ((value: { payload: unknown }) => void) }))
const savedViewApi = vi.hoisted(() => ({ listSavedPrViewMatches: vi.fn(), previewSavedPrViewMatches: vi.fn() }))
const APP_EVENT_NAMES = [PR_INBOX_CHANGED_EVENT, ADVISORY_CORPUS_STATUS_EVENT, ADVISORY_CORPUS_ERROR_EVENT, PROVIDER_ACCOUNTS_RESTORED_EVENT]

vi.mock('@/types/generated/bindings', () => ({
  commands: {
    getGuiBusPrincipal: vi.fn().mockResolvedValue({ status: 'ok', data: 'gui-human' }),
    getAppSettings: vi.fn().mockResolvedValue({ status: 'ok', data: { general: { restoreSessionOnLaunch: false }, appearance: { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: 13, contentWidth: 'fluid' }, performance: { graphPageSize: 5000, graphNodeLimit: 200000, refreshIntervalMs: 15000, reconciliationIntervalMs: 60000 }, keyboard: { bindings: {} } } }),
    getScheduledAdvisoryCorpusStatus: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  },
  PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 },
  ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 },
}))
vi.mock('@tauri-apps/api/core', async importOriginal => ({ ...(await importOriginal<typeof import('@tauri-apps/api/core')>()), isTauri: () => true }))
vi.mock('@tauri-apps/api/event', async importOriginal => ({ ...(await importOriginal<typeof import('@tauri-apps/api/event')>()), listen: event.listen }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({
  onCloseRequested: vi.fn().mockResolvedValue(() => undefined),
  onFocusChanged: vi.fn().mockResolvedValue(() => undefined),
}) }))
vi.mock('@/api/savedPrViews', () => savedViewApi)
vi.mock('@/composables/useRepositoryAutoRefresh', () => ({ useRepositoryAutoRefresh: vi.fn() }))
vi.mock('@/composables/useRemoteConnectionsWindow', () => ({ useRemoteConnectionsWindow: vi.fn() }))
vi.mock('@/composables/useLocalCloneWindow', () => ({ useLocalCloneWindow: vi.fn() }))
vi.mock('@/composables/useCredentialWarnings', () => ({ useCredentialWarnings: vi.fn() }))
vi.mock('@/composables/useSessionPersistence', () => ({ useSessionPersistence: vi.fn(), restoreSession: vi.fn() }))
vi.mock('@/composables/usePullRequestFactRefresh', () => ({ usePullRequestFactRefresh: () => Promise.resolve() }))
vi.mock('@/composables/useProviderAccountsBootstrap', () => ({ bootstrapProviderAccounts: vi.fn() }))

it('reloads a selected repository PR view while the inbox is unmounted', async () => {
  const pinia = createPinia()
  const shell = useShellStore(pinia)
  const dashboard = usePullRequestDashboardStore(pinia)
  const inbox = usePullRequestInboxStore(pinia)
  const views = useSavedPrViewsStore(pinia)
  const view = customView()
  const row = inboxRow(1)
  shell.navigate({ view: 'repository', surface: 'pullRequests' })
  dashboard.activeView = { accountId: view.providerAccountId, filter: view.filter }
  views.providerAccountId = view.providerAccountId
  views.views = [view]
  views.selectedViewId = view.id
  inbox.nextPollAt = Date.now() + PR_INBOX_POLL.floorMs
  const load = vi.spyOn(inbox, 'load').mockResolvedValue(undefined)
  savedViewApi.listSavedPrViewMatches.mockResolvedValue({
    rows: [{ pullRequest: row.pullRequest, repositoryRemoteId: row.repositoryRemoteId, repositoryFullPath: row.repositoryFullPath }],
    truncated: false,
  })
  savedViewApi.previewSavedPrViewMatches.mockResolvedValue(matchPreview({ matched: 1 }))
  event.listen.mockImplementation((name: string, handler: (value: { payload: unknown }) => void) => {
    if (name === PR_INBOX_CHANGED_EVENT) event.changed = handler
    return Promise.resolve(event.unlisten)
  })

  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  try {
    await flushPromises()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('pullRequests')
    expect(wrapper.find('[data-ui="pr-inbox"]').exists()).toBe(false)
    expect(event.listen).toHaveBeenCalledWith(PR_INBOX_CHANGED_EVENT, expect.any(Function))
    expect(event.listen).toHaveBeenCalledWith(PROVIDER_ACCOUNTS_RESTORED_EVENT, expect.any(Function))
    expect(event.changed).not.toBeNull()

    event.changed?.({ payload: { connectionIds: [row.connectionId], repositories: [] } })
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(1)
    expect(dashboard.viewRows).toHaveLength(1)
    expect(dashboard.items).toEqual([row.pullRequest])
    expect(views.matchCounts[view.id]?.matched).toBe(dashboard.items.length)
  } finally {
    wrapper.unmount()
    expect(event.unlisten).toHaveBeenCalledTimes(APP_EVENT_NAMES.length)
    vi.restoreAllMocks()
  }
})

it('starts corpus event listeners when the app mounts without a dependency diff', async () => {
  event.listen.mockClear().mockResolvedValue(event.unlisten)
  const wrapper = shallowMount(App, { global: { plugins: [createPinia()] } })
  try {
    await flushPromises()
    const corpusEvents = event.listen.mock.calls.map(call => call[0]).filter(name =>
      name === ADVISORY_CORPUS_STATUS_EVENT || name === ADVISORY_CORPUS_ERROR_EVENT)
    expect(corpusEvents).toEqual([ADVISORY_CORPUS_STATUS_EVENT, ADVISORY_CORPUS_ERROR_EVENT])
  } finally {
    wrapper.unmount()
  }
})

it('reloads accounts after the restoration listener is registered', async () => {
  const deferred = { complete: null as (() => void) | null }
  event.listen.mockImplementation((name: string) => {
    if (name !== PROVIDER_ACCOUNTS_RESTORED_EVENT) return Promise.resolve(event.unlisten)
    return new Promise<() => void>(resolve => { deferred.complete = () => resolve(event.unlisten) })
  })
  vi.mocked(bootstrapProviderAccounts).mockClear()
  const wrapper = shallowMount(App, { global: { plugins: [createPinia()] } })
  try {
    await flushPromises()
    expect(event.listen).toHaveBeenCalledWith(PROVIDER_ACCOUNTS_RESTORED_EVENT, expect.any(Function))
    expect(bootstrapProviderAccounts).not.toHaveBeenCalledWith(true)
    expect(deferred.complete).not.toBeNull()
    deferred.complete?.()
    await flushPromises()
    expect(bootstrapProviderAccounts).toHaveBeenCalledWith(true)
  } finally {
    wrapper.unmount()
  }
})

it('publishes restoration revisions after account reloads with unchanged connected accounts', async () => {
  const pinia = createPinia()
  const providers = useProvidersStore(pinia)
  event.listen.mockClear().mockResolvedValue(event.unlisten)
  vi.mocked(bootstrapProviderAccounts).mockClear().mockResolvedValue(undefined)
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  try {
    await flushPromises()
    const revision = providers.accountRestorationRevision
    expect(revision).toBeGreaterThan(0)
    expect(providers.accounts).toHaveLength(0)
    const restored = event.listen.mock.calls.find(call => call[0] === PROVIDER_ACCOUNTS_RESTORED_EVENT)?.[1] as
      ((value: { payload: unknown }) => void) | undefined
    expect(restored).toBeTypeOf('function')
    restored?.({ payload: null })
    await flushPromises()
    expect(providers.accountRestorationRevision).toBe(revision + 1)
    expect(providers.accounts).toHaveLength(0)
    expect(bootstrapProviderAccounts).toHaveBeenCalledWith(true)
  } finally {
    wrapper.unmount()
  }
})

it('offers a resize retry through the message centre and clears it on success', async () => {
  event.listen.mockClear().mockResolvedValue(event.unlisten)
  const pinia = createPinia()
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  try {
    const retry = vi.fn().mockResolvedValue(undefined)
    const shell = wrapper.getComponent(GcAppShell)
    shell.vm.$emit('windowFailure', { edge: 'North', message: 'Resize blocked', retry })
    const messages = useMessagesStore(pinia)
    const failures = messages.items.filter(item => item.key === 'window:resize:North')
    expect(failures).toMatchObject([{ key: 'window:resize:North', text: 'Resize blocked',
      action: { label: WINDOW_CHROME_COPY.retry } }])
    expect(failures).toHaveLength(1)
    await failures[0]!.action!.run()
    expect(retry).toHaveBeenCalledOnce()
    shell.vm.$emit('windowSuccess', 'North')
    expect(messages.items.filter(item => item.key === 'window:resize:North')).toHaveLength(0)
  } finally {
    wrapper.unmount()
  }
})

it('renders recent repositories and starts session restoration while account approval is unresolved', async () => {
  const pinia = createPinia()
  const recent = useRecentRepositories(pinia)
  const settings = useSettingsStore(pinia)
  const providers = useProvidersStore(pinia)
  providers.accountsLoading = true
  const entries = Array.from({ length: 3 }, (_, index) => ({
    path: `/repos/cached-${index}`, openedAt: index + 1,
  }))
  const population = entries.length
  expect(population).toBeGreaterThan(2)
  let completeRead: (() => void) | undefined
  const load = vi.spyOn(recent, 'load').mockImplementation(() => new Promise<void>(resolve => {
    completeRead = () => {
      recent.repositories = entries
      recent.initialLoadPending = false
      resolve()
    }
  }))
  const loadSettings = vi.spyOn(settings, 'load').mockResolvedValue(true)
  const restore = vi.mocked(restoreSession).mockClear().mockResolvedValue(true)
  vi.mocked(bootstrapProviderAccounts).mockClear().mockImplementationOnce(() => new Promise<void>(() => {}))
  event.listen.mockReset().mockResolvedValue(event.unlisten)
  const app = shallowMount(App, { global: { plugins: [pinia] } })
  const list = mount(GcRecentRepositories, { global: { plugins: [pinia] } })
  try {
    await flushPromises()
    expect(bootstrapProviderAccounts).toHaveBeenCalledWith(true)
    expect(load).toHaveBeenCalledOnce()
    expect(list.get('[role="status"]').text()).toContain(WORKSPACE_COPY.checking)
    expect(list.text()).not.toContain(DASHBOARD_COPY.noRecent)
    if (completeRead === undefined) throw new Error('App did not start the recent repository read')
    completeRead()
    await flushPromises()
    expect(loadSettings).toHaveBeenCalledOnce()
    expect(restore).toHaveBeenCalledOnce()
    expect(providers.accountsLoading).toBe(true)
    expect(recent.repositories).toHaveLength(population)
    expect(list.findAllComponents(GcRepoCard)).toHaveLength(population)
  } finally {
    list.unmount()
    app.unmount()
    vi.restoreAllMocks()
  }
})
