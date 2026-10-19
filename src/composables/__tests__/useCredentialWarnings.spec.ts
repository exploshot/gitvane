import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import App from '@/App.vue'
import { CREDENTIAL_WARNING_KEY, CREDENTIAL_WARNING_LISTENER_KEY } from '@/constants/credentialStore'
import { useAgentBusStore } from '@/stores/agentBus'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useSettingsStore } from '@/stores/settings'

const windowMocks = vi.hoisted(() => ({ listen: vi.fn(), stop: vi.fn(), onCloseRequested: vi.fn() }))
vi.mock('@tauri-apps/api/core', async importOriginal => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(), isTauri: vi.fn(() => true),
}))
vi.mock('@tauri-apps/api/window', async importOriginal => ({
  ...await importOriginal<typeof import('@tauri-apps/api/window')>(),
  getCurrentWindow: () => ({ listen: windowMocks.listen, onCloseRequested: windowMocks.onCloseRequested }),
}))
vi.mock('@/composables/useLocalCloneWindow', () => ({ useLocalCloneWindow: vi.fn() }))
vi.mock('@/composables/usePullRequestFactRefresh', () => ({ usePullRequestFactRefresh: vi.fn(async () => undefined) }))
vi.mock('@/composables/usePullRequestInboxAutoRefresh', () => ({ usePullRequestInboxAutoRefresh: vi.fn() }))
vi.mock('@/composables/useRemoteConnectionsWindow', () => ({ useRemoteConnectionsWindow: vi.fn() }))
vi.mock('@/composables/useRepositoryAutoRefresh', () => ({ useRepositoryAutoRefresh: vi.fn() }))
vi.mock('@/composables/useSessionPersistence', () => ({
  useSessionPersistence: vi.fn(), restoreSession: vi.fn(async () => undefined),
}))
vi.mock('@/composables/useProviderAccountsBootstrap', () => ({ bootstrapProviderAccounts: vi.fn(async () => undefined) }))
vi.mock('@/api/agentBus', async importOriginal => ({
  ...await importOriginal<typeof import('@/api/agentBus')>(),
  getGuiBusPrincipal: vi.fn(async () => 'gui-human'),
}))

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks() })
beforeEach(() => {
  windowMocks.listen.mockReset()
  windowMocks.stop.mockReset()
  windowMocks.onCloseRequested.mockReset().mockResolvedValue(windowMocks.stop)
})

function mountApp() {
  const pinia = createPinia()
  const providers = useProvidersStore(pinia)
  const subscribeCredentialWarnings = vi.spyOn(providers, 'subscribeCredentialWarnings')
  vi.spyOn(useRecentRepositories(pinia), 'load').mockResolvedValue()
  vi.spyOn(useSettingsStore(pinia), 'initializeAppearance').mockImplementation(() => undefined)
  vi.spyOn(useSettingsStore(pinia), 'load').mockResolvedValue(false)
  vi.spyOn(useDependencyInsightsStore(pinia), 'startCorpusEvents').mockImplementation(() => undefined)
  vi.spyOn(useDependencyInsightsStore(pinia), 'stopCorpusEvents').mockImplementation(() => undefined)
  vi.spyOn(useAgentBusStore(pinia), 'stop').mockImplementation(() => undefined)
  const wrapper = mount(App, { global: { plugins: [pinia], stubs: {
    GcAppShell: { template: '<div><slot /><slot name="rail" /><slot name="topbar" /><slot name="statusbar" /></div>' },
    GcIssueHoverWorkspace: { template: '<div><slot /></div>' },
    GcNavigationRail: true, GcTopBar: true, GcStatusBar: true, GcToastHost: true,
    GcHistoryPurgeWizard: true, GcKeyboardShortcutsModal: true, GcDashboardView: true,
    GcRepositoryView: true, GcPullRequestsView: true, GcReviewWorkspaceView: true,
    GcAgentsView: true, GcSettingsView: true,
  } } })
  return { wrapper, messages: useMessagesStore(pinia), subscribeCredentialWarnings }
}

it('publishes one warning from the provider listener with App mounted', async () => {
  let publish: ((event: { payload: unknown }) => void) | undefined
  windowMocks.listen.mockImplementation(async (_name, handler) => {
    publish = handler
    return windowMocks.stop
  })
  const { wrapper, messages, subscribeCredentialWarnings } = mountApp()
  await flushPromises()
  expect(subscribeCredentialWarnings).toHaveBeenCalledOnce()
  publish?.({ payload: 'credential helper failed' })
  const warnings = messages.items.filter(item => item.key === CREDENTIAL_WARNING_KEY)
  expect(warnings).toHaveLength(1)
  expect(warnings[0]?.count).toBe(1)
  wrapper.unmount()
  expect(windowMocks.stop).toHaveBeenCalled()
})

it('publishes one listener setup failure from the provider action with App mounted', async () => {
  windowMocks.listen.mockRejectedValueOnce(new Error('listener unavailable'))
  const { messages, subscribeCredentialWarnings } = mountApp()
  await flushPromises()
  expect(subscribeCredentialWarnings).toHaveBeenCalledOnce()
  const warnings = messages.items.filter(item => item.key === CREDENTIAL_WARNING_LISTENER_KEY)
  expect(warnings).toHaveLength(1)
  expect(warnings[0]?.count).toBe(1)
})
