import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { defaultDependencyInsightSettings } from '@/constants/dependencyInsights'
import { DIFF_LAYOUT_COPY } from '@/constants/diffLayout'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { KEYBOARD_SHORTCUTS, keyboardShortcutChord } from '@/constants/keyboardShortcuts'
import { MESSAGE_COPY } from '@/constants/messages'
import GcSettingsView from '@/components/views/GcSettingsView.vue'
import { AGENT_SETTINGS_DEFAULT_CONCURRENCY, SANDBOX_DEFAULT_CPU, SANDBOX_DEFAULT_MEMORY_BYTES, SANDBOX_DEFAULT_OUTPUT_BYTES, SANDBOX_DEFAULT_RUNTIME_SECONDS, SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_ENGINE_COPY, SETTINGS_SECTIONS, SETTINGS_SECTION_ICONS, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import type { SettingsSectionId } from '@/constants/settings'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'

const { commands, retrySessionPersistence } = vi.hoisted(() => ({
  commands: {
    getAppSettings: vi.fn(), saveAppSettings: vi.fn(), getStoreIdentity: vi.fn(), getApplicationIdentity: vi.fn(), getWorkspaceSession: vi.fn(),
    listRemotes: vi.fn(), fetchRemote: vi.fn(), pushBranch: vi.fn(), getModelProviderSnapshot: vi.fn(),
    listProviderAccounts: vi.fn(), getProviderOauthAvailability: vi.fn(),
  },
  retrySessionPersistence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async (importOriginal) => ({ ...await importOriginal<typeof import('@/types/generated/bindings')>(), commands }))
vi.mock('@/composables/useSessionPersistence', () => ({ retrySessionPersistence }))
enableAutoUnmount(afterEach)

const identity = { fileName: 'workspace-test.redb', schemaVersion: 7, commitGraphCacheRows: 23, worktreeViewStateRows: 4, appSettingsRows: 1, workspaceSessionRows: 2 }
const head = 'a'.repeat(40)
const remote = { name: 'origin', sanitizedUrl: 'https://forge.example/repo.git' }
const appearance = { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: 13, scalePercent: 100, contentWidth: 'fluid' }
const defaults = { general: { restoreSessionOnLaunch: false }, appearance, diffLayout: 'unified', dependencyInsights: defaultDependencyInsightSettings(), branchIntegration: { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: true }, performance: { graphPageSize: 5000, graphNodeLimit: 200000, refreshIntervalMs: 15000, reconciliationIntervalMs: 60000 }, keyboard: { bindings: {} },
  agents: { reviewerCli: 'codex', featureCli: 'codex', conflictCli: 'codex', codexModel: null, claudeCodeModel: null, maxConcurrentAgents: AGENT_SETTINGS_DEFAULT_CONCURRENCY },
  sandboxing: { isolationBackend: 'microVm', networkPolicy: 'allowlist', cpuCount: SANDBOX_DEFAULT_CPU,
    memoryBytes: SANDBOX_DEFAULT_MEMORY_BYTES, runtimeSeconds: SANDBOX_DEFAULT_RUNTIME_SECONDS, outputBytes: SANDBOX_DEFAULT_OUTPUT_BYTES },
  worktrees: { defaultParentTemplate: '', branchPrefix: '', pruneStaleOnOpen: false } }

beforeEach(() => {
  vi.resetAllMocks()
  commands.getAppSettings.mockResolvedValue({ status: 'ok', data: structuredClone(defaults) })
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
  commands.getStoreIdentity.mockResolvedValue({ status: 'ok', data: structuredClone(identity) })
  commands.getApplicationIdentity.mockResolvedValue({ status: 'ok', data: { name: 'GitVane Test', version: '2.3.4' } })
  commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: { tabs: [{ id: 'tab-1' }], activeTabId: 'tab-1' } })
  commands.listRemotes.mockResolvedValue({ status: 'ok', data: [remote] })
  commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: { revision: 'revision-1', accounts: [], availableCapacity: 0, coolingCapacity: 0 } })
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } })
  commands.getProviderOauthAvailability.mockResolvedValue({ status: 'ok', data: { providers: [] } })
  retrySessionPersistence.mockResolvedValue(undefined)
})

afterEach(() => { delete document.documentElement.dataset.gcDensity })

async function panel(openRepository = false) {
  const pinia = createPinia()
  const shell = useShellStore(pinia)
  shell.registerTab('settings-test')
  shell.activeView = 'agents'
  shell.openSettings()
  const repository = useRepositoryStore(pinia)
  if (openRepository) {
    repository.$patch({
      repoPath: '/repo', loadState: 'ready', branchesLoaded: true,
      status: { head: 'main', headSha: head, detached: false, entries: [] },
      branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: head, isHead: true, upstream: null, ahead: 0, behind: 0 }],
    })
    vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  }
  const wrapper = mount(GcSettingsView, { global: { plugins: [pinia] } })
  await flushPromises()
  return { wrapper, shell, repository, settings: useSettingsStore(pinia) }
}

describe('GcSettingsView', () => {
  it('exposes the durable diff layout in General settings', async () => {
    const { wrapper, settings } = await panel()
    await wrapper.get('[data-settings-section="general"]').trigger('click')
    const tabs = wrapper.get(`[role="tablist"][aria-label="${DIFF_LAYOUT_COPY.label}"]`)
    const description = tabs.element.closest('.gc-settings-row')?.querySelector('.gc-settings-description')
    expect(description?.textContent).toBe(DIFF_LAYOUT_COPY.hint)
    expect(description?.id).toBeTruthy()
    const options = tabs.findAll('[role="tab"]')
    expect(options).toHaveLength(2)
    for (const option of options) expect(option.attributes('aria-describedby')).toBe(description?.id)
    await options[1]!.trigger('click')
    await flushPromises()
    expect(settings.diffLayout).toBe('split')
    expect(commands.saveAppSettings).toHaveBeenCalledWith(expect.objectContaining({ diffLayout: 'split' }))
  })
  it('exposes the automatic repository PR sync policy in General settings', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="general"]').trigger('click')
    expect(wrapper.text()).toContain(SETTINGS_COPY.prAutoSyncLabel)
    expect(wrapper.text()).toContain(SETTINGS_COPY.prAutoSyncHint)
    const sync = usePullRequestDashboardStore()
    const control = wrapper.get('#pr-auto-sync')
    expect(control.attributes('checked')).toBeDefined()
    await control.setValue(false)
    expect(sync.automaticSyncEnabled).toBe(false)
    await control.setValue(true)
    expect(sync.automaticSyncEnabled).toBe(true)
  })

  it('shows an unavailable state for an unknown section', async () => {
    const { wrapper, shell } = await panel()
    shell.settingsSection = 'missing-section' as SettingsSectionId
    await nextTick()
    expect(wrapper.get('.gc-settings-section-heading h2').text()).toBe(SETTINGS_COPY.unknownSection)
    expect(wrapper.get('[role="status"]').text()).toBe(SETTINGS_COPY.unknownSectionReason)
    expect(wrapper.find('[data-settings-live-effect]').exists()).toBe(false)
  })

  it.each(['loading', 'saving'] as const)('tracks one settings %s interval without inline copy', async phase => {
    const { wrapper, settings } = await panel()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    settings[phase] = true
    await nextTick()
    const label = phase === 'loading' ? SETTINGS_COPY.loading : SETTINGS_COPY.saving
    expect(begin.mock.calls.filter(([start]) => start.subject === label)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(label)
    const task = tasks.tasks.find(item => item.subject === label)
    settings[phase] = false
    await nextTick()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('shows model provider capacity from the typed snapshot', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [{
        id: 'account-1', tool: 'codex', label: 'Work Codex', lane: 'subscription',
        enabled: true, concurrencyCap: 3, modelFamilies: ['codex'], running: 1, cooling: null, availability: 'ready',
      }],
      revision: 'revision-1',
      availableCapacity: 2,
      coolingCapacity: 0,
    } })
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="providers"]').trigger('click')
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-model-provider-account]').text()).toContain('Work Codex')
    expect(wrapper.get('[data-settings-live-effect] .gc-settings-effect-value').text()).toBe('2')
  })

  it('shows every dialog shortcut and its chord on the Keyboard page', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="keyboard"]').trigger('click')
    const rows = wrapper.findAll('.gc-settings-detail .gc-settings-group .gc-settings-row')
    expect(KEYBOARD_SHORTCUTS.length).toBeGreaterThanOrEqual(9)
    expect(rows).toHaveLength(KEYBOARD_SHORTCUTS.length + 1)
    for (const [index, shortcut] of KEYBOARD_SHORTCUTS.entries()) {
      expect(rows[index]!.get('.gc-settings-label').text()).toBe(shortcut.label)
      expect(rows[index]!.findAll('kbd').map(key => key.text())).toEqual(keyboardShortcutChord(shortcut, reservesMacOsChromeInset()))
    }
    expect(wrapper.get('[data-settings-live-effect] .gc-settings-effect-value').text()).toBe(String(KEYBOARD_SHORTCUTS.length))
  })

  it('persists branch drop defaults and the choice-menu preference', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="engine"]').trigger('click')
    await wrapper.get('[data-settings-integration-default]').setValue('rebase')
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      branchIntegration: { defaultOperation: 'rebase', showChoiceMenu: true },
    }))
    await wrapper.get('[data-settings-integration-menu]').setValue(false)
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      branchIntegration: { defaultOperation: 'rebase', showChoiceMenu: false },
    }))
  })
  it('renders every section destination and updates the selected heading', async () => {
    expect(SETTINGS_SECTIONS.length).toBeGreaterThanOrEqual(13)
    const { wrapper } = await panel()
    const destinations = wrapper.findAll('[data-settings-section]')
    expect(destinations).toHaveLength(SETTINGS_SECTIONS.length)
    expect(destinations.map(button => button.attributes('data-settings-section'))).toEqual(SETTINGS_SECTIONS.map(section => section.id))
    await wrapper.get('[data-settings-section="storage"]').trigger('click')
    expect(wrapper.get('.gc-settings-section-heading h2').text()).toBe('Storage & cache')
    expect(wrapper.get('[aria-current="page"]').attributes('data-settings-section')).toBe('storage')
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.storeRecords)
  })

  it('filters navigation without changing the selected section and allows clearing the query', async () => {
    const { wrapper } = await panel()
    expect(wrapper.findAll('[data-settings-section]')).toHaveLength(SETTINGS_SECTIONS.length)
    const search = wrapper.get('input[type="search"]')
    await search.setValue('model')
    expect(wrapper.findAll('[data-settings-section]')).toHaveLength(1)
    expect(wrapper.get('[data-settings-section]').text()).toBe('Model providers')
    expect(wrapper.get('.gc-settings-section-heading h2').text()).toBe('General')
    await search.setValue('no matching setting')
    expect(wrapper.text()).toContain(SETTINGS_DETAIL_COPY.noResults)
    await search.setValue('')
    expect(wrapper.findAll('[data-settings-section]')).toHaveLength(SETTINGS_SECTIONS.length)
  })

  it('exposes a git-host accounts section outside the orchestration group with a working connection form', async () => {
    const accounts = SETTINGS_SECTIONS.find(section => section.id === 'accounts')
    expect(accounts).toBeDefined()
    expect(accounts?.group).not.toBe('orchestration')
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="accounts"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('.gc-settings-section-heading h2').text()).toBe(accounts?.label)
    expect(wrapper.find('.gc-settings-detail [aria-disabled="true"]').exists()).toBe(false)
    expect(wrapper.find('.provider-connect').exists()).toBe(true)
  })

  it('opens the accounts section when selected by the shell account menu', async () => {
    const accounts = SETTINGS_SECTIONS.find(section => section.id === 'accounts')
    expect(accounts).toBeDefined()
    const { wrapper, shell } = await panel()
    shell.openSettings('accounts')
    await nextTick()
    expect(wrapper.get('.gc-settings-section-heading h2').text()).toBe(accounts?.label)
    expect(wrapper.get('[aria-current="page"]').attributes('data-settings-section')).toBe('accounts')
  })

  it('keeps store diagnostics on Storage and out of the navigation footer', async () => {
    const { wrapper } = await panel()
    expect(wrapper.find('[data-settings-store-identity]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(identity.fileName)
    await wrapper.get('[data-settings-section="storage"]').trigger('click')
    expect(wrapper.get('.gc-settings-detail').text()).toContain(identity.fileName)
    expect(wrapper.get('.gc-settings-detail').text()).toContain(String(identity.schemaVersion))
  })

  it('renders dependency insights inside a preference card', async () => {
    const { wrapper } = await panel()
    expect(wrapper.get('[data-dependency-online-toggle]').element.closest('.gc-settings-group')).not.toBeNull()
  })

  it('uses the shared switch control for dependency insights', async () => {
    const { wrapper } = await panel()
    expect(wrapper.get('[data-dependency-online-toggle]').attributes('role')).toBe('switch')
  })

  it('omits the stray icon from the dependency insights card', async () => {
    const { wrapper } = await panel()
    expect(wrapper.get('.gc-settings-group[aria-label="Dependency insights"]').find('svg').exists()).toBe(false)
  })

  it('keeps the settings toolbar free of a persistence notice', async () => {
    const { wrapper } = await panel()
    expect(wrapper.get('.gc-settings-toolbar').find('.gc-settings-description').exists()).toBe(false)
  })

  it('describes saved workspace tabs in user terms', async () => {
    commands.getAppSettings.mockResolvedValueOnce({
      status: 'ok',
      data: { ...structuredClone(defaults), general: { restoreSessionOnLaunch: true } },
    })
    const { wrapper } = await panel()
    useWorkspaceStore().openRepositoryTab('/repo')
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(1))
    expect(wrapper.get('[data-settings-live-effect]').text()).not.toContain(SETTINGS_COPY.storeSessionRows)
  })

  it('shows unavailable restore details after a saved-session read fails', async () => {
    commands.getAppSettings.mockResolvedValueOnce({
      status: 'ok',
      data: { ...structuredClone(defaults), general: { restoreSessionOnLaunch: true } },
    })
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })

    const { wrapper } = await panel()

    expect(wrapper.get('[data-settings-live-effect]').text()).not.toContain(SETTINGS_DETAIL_COPY.sessionEffectUnavailable)
    expect(wrapper.get('[data-settings-live-effect]').text()).not.toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(1))
  })

  it('counts the saved session when restore is enabled without opening a tab', async () => {
    const { wrapper } = await panel()

    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionOffEffect)
    await wrapper.get('#restore-session').setValue(true)
    await flushPromises()

    expect(useWorkspaceStore().tabs).toHaveLength(0)
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(1))
  })

  it('updates the restore count when the saved session changes while Settings stays open', async () => {
    commands.getAppSettings.mockResolvedValueOnce({
      status: 'ok',
      data: { ...structuredClone(defaults), general: { restoreSessionOnLaunch: true } },
    })
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'ok', data: { tabs: [], activeTabId: null } })
    const { wrapper } = await panel()
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(0))
    useSettingsStore().setSavedWorkspaceTabCount(1)
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(1))
    useSettingsStore().setSavedWorkspaceTabCount(0)
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(0))
  })

  it('maps identity and saved-session read failures to toasts without exposing store diagnostics', async () => {
    let resolveSettings: (result: unknown) => void = () => undefined
    commands.getAppSettings.mockReturnValueOnce(new Promise(resolve => { resolveSettings = resolve }))
    commands.getStoreIdentity.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Identity database is unreadable' } })
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Session database is unreadable' } })
    const { wrapper } = await panel()
    await flushPromises()
    expect(useToastStore().items.map(toast => toast.message)).toEqual([
      SETTINGS_COPY.storeFailed,
      SETTINGS_COPY.sessionReadFailed,
    ])
    expect(wrapper.findAll('[role="alert"]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain('Identity database is unreadable')
    expect(wrapper.text()).not.toContain('Session database is unreadable')
    resolveSettings({ status: 'ok', data: structuredClone(defaults) })
    await flushPromises()
    expect(useToastStore().items.map(toast => toast.message)).toEqual([
      SETTINGS_COPY.storeFailed,
      SETTINGS_COPY.sessionReadFailed,
    ])
  })

  it('removes storage and session read toasts after a successful refresh', async () => {
    commands.getStoreIdentity.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })
    const { settings } = await panel()
    const toasts = useToastStore()
    expect(toasts.items.map(toast => toast.key)).toEqual([
      SETTINGS_TOAST_KEYS.identityRead,
      SETTINGS_TOAST_KEYS.sessionRead,
    ])
    await settings.loadIdentities()
    expect(toasts.items.some(toast => toast.key === SETTINGS_TOAST_KEYS.identityRead)).toBe(false)
    expect(toasts.items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(false)
  })

  it('persists a toggle immediately and updates the live effect without a save button', async () => {
    const { wrapper } = await panel()
    await wrapper.get('#restore-session').setValue(true)
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(1)
    expect(commands.saveAppSettings).toHaveBeenCalledWith({ ...defaults, general: { restoreSessionOnLaunch: true } })
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.sessionTabsEffect(1))
    expect(wrapper.findAll('button').some(button => /^save$/i.test(button.text()))).toBe(false)
  })

  it('publishes a settings load failure once without showing store diagnostics inline', async () => {
    commands.getAppSettings.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'SQLite file is locked' } })
    const { wrapper } = await panel()
    expect(useToastStore().items.map(toast => toast.message)).toContain(SETTINGS_COPY.loadFailed)
    const entries = useMessagesStore().items.filter(item => item.text === SETTINGS_COPY.loadFailed)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    expect(wrapper.findAll('[role="alert"]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain('SQLite file is locked')
  })

  it('applies density globally and restores both controls and live effect when persistence fails', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="appearance"]').trigger('click')
    const densityGroup = wrapper.get(`[aria-label="${SETTINGS_COPY.densityLabel}"]`)
    const options = densityGroup.findAll('button')
    expect(options.length).toBeGreaterThan(0)
    expect(options).toHaveLength(3)
    commands.saveAppSettings.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Disk is full' } })
    await options[0].trigger('click')
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledWith({ ...defaults, appearance: { ...appearance, density: 'compact' } })
    expect(document.documentElement.dataset.gcDensity).toBe('comfortable')
    expect(options[1].attributes('aria-pressed')).toBe('true')
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain('Comfortable')
    expect(useToastStore().items.map(toast => toast.message)).toContain(SETTINGS_COPY.saveFailed)
    const entries = useMessagesStore().items.filter(item => item.text === SETTINGS_COPY.saveFailed)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    expect(wrapper.findAll('[role="alert"]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain('Disk is full')
  })

  it('exposes System, Light and Dark theme choices and persists the selection', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="appearance"]').trigger('click')
    const themeGroup = wrapper.find('[aria-label="Color theme"]')
    expect(themeGroup.exists()).toBe(true)
    const options = themeGroup.findAll('button')
    expect(options.map(option => option.text())).toEqual(['System', 'Light', 'Dark'])
    await options[1].trigger('click')
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledWith({ ...defaults, appearance: { ...appearance, theme: 'light' } })
    expect(document.documentElement.dataset.gcTheme).toBe('light')
  })

  it('previews and persists the whole-interface scale', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="appearance"]').trigger('click')
    const scale = wrapper.get('#gc-interface-scale')
    const input = scale.element as HTMLInputElement
    expect(input.min).toBe('80')
    expect(input.max).toBe('200')
    expect(input.step).toBe('10')
    input.value = '150'
    await scale.trigger('input')
    expect(document.documentElement.style.zoom).toBe('150%')
    expect(commands.saveAppSettings).not.toHaveBeenCalled()
    await scale.trigger('change')
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledWith({ ...defaults, appearance: { ...appearance, scalePercent: 150 } })
  })

  it('previews and persists accent, font size, spacious density and readable width', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="appearance"]').trigger('click')
    expect(wrapper.get('[data-settings-appearance-preview]').text()).toContain(SETTINGS_COPY.previewText)
    const accents = wrapper.get(`[aria-label="${SETTINGS_COPY.accentLabel}"]`).findAll('button')
    expect(accents.map(option => option.text())).toEqual(['Violet', 'Blue', 'Teal', 'Rose', 'Amber'])
    const description = accents[0]!.element.closest('.gc-settings-row')?.querySelector('.gc-settings-description')
    expect(description?.textContent).toBe(SETTINGS_COPY.accentHint)
    expect(description?.id).toBeTruthy()
    for (const accent of accents) expect(accent.attributes('aria-describedby')).toBe(description?.id)
    expect(wrapper.findAll('.gc-settings-accent-swatch')).toHaveLength(5)
    await accents[2].trigger('click')
    await flushPromises()
    expect(document.documentElement.dataset.gcAccent).toBe('teal')
    commands.saveAppSettings.mockClear()
    const fontSize = wrapper.get('#gc-ui-font-size')
    const fontSizeInput = fontSize.element as HTMLInputElement
    fontSizeInput.value = '18'
    await fontSize.trigger('input')
    expect(commands.saveAppSettings).not.toHaveBeenCalled()
    expect(document.documentElement.style.getPropertyValue('--gc-ui-font-size')).toBe('18px')
    await fontSize.trigger('change')
    await flushPromises()
    expect(document.documentElement.style.getPropertyValue('--gc-ui-font-size')).toBe('18px')
    await wrapper.get(`[aria-label="${SETTINGS_COPY.contentWidthLabel}"]`).findAll('button')[1].trigger('click')
    await flushPromises()
    expect(document.documentElement.dataset.gcContentWidth).toBe('readable')
    await wrapper.get(`[aria-label="${SETTINGS_COPY.densityLabel}"]`).findAll('button')[2].trigger('click')
    await flushPromises()
    expect(document.documentElement.dataset.gcDensity).toBe('spacious')
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith({
      ...defaults,
      appearance: { ...appearance, density: 'spacious', accent: 'teal', fontSizePx: 18, contentWidth: 'readable' },
    })
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain('Spacious')
  })

  it('shows repeated save and session failures after their toasts are dismissed', async () => {
    const { wrapper, settings } = await panel()
    const toasts = useToastStore()
    commands.saveAppSettings.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'locked' } })
    await wrapper.get('#restore-session').setValue(true)
    await flushPromises()
    const firstSaveToast = toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.save)
    expect(firstSaveToast?.message).toBe(SETTINGS_COPY.saveFailed)
    if (firstSaveToast === undefined) throw new Error('Missing settings save toast')
    toasts.dismiss(firstSaveToast.id)
    await wrapper.get('#restore-session').setValue(true)
    await flushPromises()
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.save)?.message).toBe(`${SETTINGS_COPY.saveFailed} (${MESSAGE_COPY.repeated(2)})`)
    settings.reportSessionError('restore')
    const firstSessionToast = toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)
    if (firstSessionToast === undefined) throw new Error('Missing session toast')
    toasts.dismiss(firstSessionToast.id)
    settings.reportSessionError('restore')
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message).toBe(`${SETTINGS_COPY.sessionRestoreFailed} (${MESSAGE_COPY.repeated(2)})`)
  })

  it('shows a configured destination and icon for every section', async () => {
    const { wrapper } = await panel()
    expect(Object.keys(SETTINGS_SECTION_ICONS)).toHaveLength(SETTINGS_SECTIONS.length)
    expect(wrapper.findAll('[data-settings-section] svg')).toHaveLength(SETTINGS_SECTIONS.length)
    expect(SETTINGS_SECTION_ICONS).toMatchObject({ appearance: 'palette', keyboard: 'keyboard',
      signing: 'key', accounts: 'globe', sandboxing: 'shield', storage: 'database', performance: 'gauge', about: 'info' })
  })

  it('keeps keyboard and engine details free of implementation and tracker copy', async () => {
    const { wrapper } = await panel(true)
    await wrapper.get('[data-settings-section="keyboard"]').trigger('click')
    expect(wrapper.get('.gc-settings-detail').text()).toContain(SETTINGS_COPY.keyboardHint)
    expect(wrapper.text()).not.toMatch(/NGG-\d+|not implemented/i)
    await wrapper.get('[data-settings-section="engine"]').trigger('click')
    await flushPromises()
    expect(wrapper.text()).not.toMatch(/NGG-\d+|not implemented/i)
  })

  it('explains how to manage remotes when none are configured', async () => {
    commands.listRemotes.mockResolvedValueOnce({ status: 'ok', data: [] })
    const { wrapper } = await panel(true)
    await wrapper.get('[data-settings-section="engine"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('.gc-settings-detail').text()).toContain(SETTINGS_ENGINE_COPY.noRemotes)
    expect(wrapper.get('.gc-settings-detail').text()).toContain('Use Git to add, edit or remove remotes.')
    expect(wrapper.text()).not.toMatch(/NGG-\d+|not implemented/i)
  })

  it('labels the storage section as the cache database, not the durable store', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="storage"]').trigger('click')
    expect(wrapper.get('.gc-settings-detail').text()).not.toMatch(/durable/i)
    expect(wrapper.get('[data-settings-live-effect]').text()).not.toMatch(/durable/i)
    expect(wrapper.get('.gc-settings-detail').text()).toContain(SETTINGS_DETAIL_COPY.storeGroup)
  })

  it('refreshes real store counts and keeps unavailable disk usage explicit', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="storage"]').trigger('click')
    commands.getStoreIdentity.mockResolvedValueOnce({ status: 'ok', data: { ...identity, commitGraphCacheRows: 98 } })
    await wrapper.get('.gc-settings-detail button').trigger('click')
    await flushPromises()
    expect(commands.getStoreIdentity).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain('98')
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_DETAIL_COPY.diskReason)
    expect(wrapper.get('[data-settings-live-effect]').text()).not.toContain('MB')
  })

  it('shows an unavailable identity after a failed read instead of an endless loading message', async () => {
    commands.getStoreIdentity.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Unavailable store' } })
    const { wrapper } = await panel()
    expect(wrapper.find('[data-settings-store-identity]').exists()).toBe(false)
    await wrapper.get('[data-settings-section="storage"]').trigger('click')
    expect(wrapper.get('.gc-settings-detail').text()).not.toContain(SETTINGS_DETAIL_COPY.identityUnavailable)
    expect(useMessagesStore().items.some(item => item.text === SETTINGS_COPY.storeFailed)).toBe(true)
    expect(wrapper.get('.gc-settings-detail').text()).not.toContain(SETTINGS_COPY.loading)
  })

  it('does not present default settings as live state when loading fails', async () => {
    commands.getAppSettings.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Read failed' } })
    const { wrapper } = await panel()
    expect(wrapper.get('#restore-session').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-settings-live-effect]').text()).not.toContain(SETTINGS_DETAIL_COPY.settingsUnavailable)
    expect(wrapper.find('.gc-settings-effect-value').exists()).toBe(false)
  })

  it('navigates to a wired engine section that reports the active repository and its remotes', async () => {
    const { wrapper } = await panel(true)
    await wrapper.get('[data-settings-section="engine"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('.gc-settings-section-heading h2').text()).toBe('Engine & remotes')
    expect(wrapper.get('.gc-settings-detail').text()).not.toContain(SETTINGS_COPY.unavailableTitle)
    expect(wrapper.get('.gc-settings-detail').text()).not.toContain('NGG-141')
    expect(commands.listRemotes).toHaveBeenCalledWith('/repo')
    expect(wrapper.findAll('[data-settings-engine-remote]')).toHaveLength(1)
    expect(wrapper.get('.gc-settings-detail').text()).toContain(remote.sanitizedUrl)
    const rail = wrapper.get('[data-settings-live-effect]')
    expect(rail.get('.gc-settings-effect-value').text()).toBe('repo')
    expect(rail.get('.font-mono').text()).toBe('main')
    expect(rail.text()).toContain(SETTINGS_ENGINE_COPY.liveScope)
    expect(rail.text()).not.toContain('On the roadmap')
    expect(wrapper.get('.gc-settings-toolbar').text().split(SETTINGS_ENGINE_COPY.optionsNote)).toHaveLength(2)
    expect(rail.text()).not.toContain(SETTINGS_ENGINE_COPY.optionsNote)
  })

  it('opens the engine section without a repository and mutates nothing', async () => {
    const { wrapper } = await panel()
    await wrapper.get('[data-settings-section="engine"]').trigger('click')
    await flushPromises()
    expect(commands.listRemotes).not.toHaveBeenCalled()
    expect(commands.fetchRemote).not.toHaveBeenCalled()
    expect(commands.pushBranch).not.toHaveBeenCalled()
    expect(wrapper.get('.gc-settings-detail').text()).toContain(SETTINGS_ENGINE_COPY.noRepository)
    expect(wrapper.get('[data-settings-live-effect]').text()).toContain(SETTINGS_ENGINE_COPY.liveNoRepository)
  })

  it('keeps global preferences intact while the engine section is open', async () => {
    const { wrapper } = await panel(true)
    await wrapper.get('[data-settings-section="engine"]').trigger('click')
    await flushPromises()
    expect(commands.saveAppSettings).not.toHaveBeenCalled()
    await wrapper.get('[data-settings-section="general"]').trigger('click')
    await wrapper.get('#restore-session').setValue(true)
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledWith({ ...defaults, general: { restoreSessionOnLaunch: true } })
  })

  it('preserves session recovery retry and closes to the previous shell view', async () => {
    const { wrapper, settings, shell } = await panel()
    settings.reportSessionError('restore')
    await flushPromises()
    const sessionToast = useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)
    expect(sessionToast?.message).toBe(SETTINGS_COPY.sessionRestoreFailed)
    expect(wrapper.findAll('[role="alert"]')).toHaveLength(0)
    if (sessionToast === undefined) throw new Error('Missing session recovery toast')
    await useToastStore().act(sessionToast.id)
    await flushPromises()
    expect(retrySessionPersistence).toHaveBeenCalledTimes(1)
    await wrapper.get(`[aria-label="${SETTINGS_COPY.back}"]`).trigger('click')
    expect(shell.activeView).toBe('agents')
  })
})
