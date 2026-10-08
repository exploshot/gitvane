import { flushPromises, shallowMount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

const commands = vi.hoisted(() => ({
  getAppSettings: vi.fn().mockResolvedValue({ status: 'ok', data: { general: { restoreSessionOnLaunch: false }, appearance: { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: 13, contentWidth: 'fluid' } } }),
  saveAppSettings: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  getWorkspaceSession: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  saveWorkspaceSession: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  getStoreIdentity: vi.fn().mockResolvedValue({ status: 'error', error: { code: 'store', message: 'unavailable' } }),
  getApplicationIdentity: vi.fn().mockResolvedValue({ status: 'error', error: { code: 'store', message: 'unavailable' } }),
  listProviderAccounts: vi.fn().mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } }),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 }, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))

import App from '@/App.vue'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

const EXPECTED_STARTUP_ACCOUNT_READS = 1

beforeEach(() => {
  vi.clearAllMocks()
  resetProviderAccountsBootstrap()
})

it('loads provider accounts once on shell mount and not on navigation', async () => {
  const pinia = createPinia()
  const shell = useShellStore(pinia)
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  await flushPromises()

  expect(commands.listProviderAccounts).toHaveBeenCalledTimes(EXPECTED_STARTUP_ACCOUNT_READS)
  shell.activeView = 'settings'
  await nextTick()
  shell.activeView = 'home'
  await flushPromises()

  expect(commands.listProviderAccounts).toHaveBeenCalledTimes(EXPECTED_STARTUP_ACCOUNT_READS)
  wrapper.unmount()
})

it('does not hijack a dashboard return when a pending repository load finishes', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'loading' })
  shell.activeView = 'repository'
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  shell.activeView = 'home'
  repository.loadState = 'ready'
  await nextTick()
  expect(shell.activeView).toBe('home')
  wrapper.unmount()
})

it('applies the default appearance before persisted settings finish loading', async () => {
  let resolveSettings: (result: unknown) => void = () => undefined
  const previousMatchMedia = Object.getOwnPropertyDescriptor(window, 'matchMedia')
  const previousTheme = document.documentElement.dataset.gcTheme
  const previousThemePreference = document.documentElement.dataset.gcThemePreference
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    value: vi.fn().mockReturnValue({ matches: false, addEventListener: vi.fn() }),
  })
  commands.getAppSettings.mockReturnValueOnce(new Promise(resolve => { resolveSettings = resolve }))
  delete document.documentElement.dataset.gcTheme
  delete document.documentElement.dataset.gcThemePreference

  const pinia = createPinia()
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })

  try {
    expect(document.documentElement.dataset.gcThemePreference).toBe('system')
    expect(document.documentElement.dataset.gcTheme).toBe('dark')

    resolveSettings({ status: 'ok', data: { general: { restoreSessionOnLaunch: false }, appearance: { density: 'comfortable', theme: 'light', accent: 'violet', fontSizePx: 13, contentWidth: 'fluid' } } })
    await flushPromises()

    expect(document.documentElement.dataset.gcThemePreference).toBe('light')
    expect(document.documentElement.dataset.gcTheme).toBe('light')
  } finally {
    wrapper.unmount()
    if (previousMatchMedia === undefined) delete (window as Partial<Window>).matchMedia
    else Object.defineProperty(window, 'matchMedia', previousMatchMedia)
    if (previousTheme === undefined) delete document.documentElement.dataset.gcTheme
    else document.documentElement.dataset.gcTheme = previousTheme
    if (previousThemePreference === undefined) delete document.documentElement.dataset.gcThemePreference
    else document.documentElement.dataset.gcThemePreference = previousThemePreference
  }
})
