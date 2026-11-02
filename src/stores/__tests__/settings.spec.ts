import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { AGENT_SETTINGS_DEFAULT_CONCURRENCY, AGENT_SETTINGS_MAX_CONCURRENCY, DEFAULT_INTERFACE_SCALE_PERCENT, DEFAULT_UI_FONT_SIZE_PX, INTERFACE_SCALE_STEP_PERCENT, MAX_INTERFACE_SCALE_PERCENT, MIN_INTERFACE_SCALE_PERCENT, SANDBOX_DEFAULT_CPU, SANDBOX_DEFAULT_MEMORY_BYTES, SANDBOX_DEFAULT_OUTPUT_BYTES, SANDBOX_DEFAULT_RUNTIME_SECONDS, SANDBOX_MAX_CPU, SETTINGS_COPY, SETTINGS_TOAST_KEYS, SETTINGS_VALIDATION_MESSAGE_IDENTITY } from '@/constants/settings'
import { MESSAGE_COPY } from '@/constants/messages'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { interfaceScalePercent } from '@/composables/interfaceScale'
import { LEGACY_REVIEW_DIFF_PREFERENCES_KEY } from '@/constants/diffLayout'

const commands = vi.hoisted(() => ({
  getAppSettings: vi.fn(), saveAppSettings: vi.fn(), getStoreIdentity: vi.fn(), getApplicationIdentity: vi.fn(), getWorkspaceSession: vi.fn(), saveWorkspaceSession: vi.fn(), getAgentSettingsStatus: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const compactSettings = { general: { restoreSessionOnLaunch: true }, appearance: { density: 'compact' as const, theme: 'system' as const, accent: 'violet' as const, fontSizePx: 13, contentWidth: 'fluid' as const }, performance: { graphPageSize: 5000, graphNodeLimit: 200000, refreshIntervalMs: 15000, reconciliationIntervalMs: 60000 }, keyboard: { bindings: {} } }
const resolvedSettings = { ...compactSettings, diffLayout: 'unified',
  agents: { reviewerCli: 'codex', featureCli: 'codex', conflictCli: 'codex', codexModel: null, claudeCodeModel: null, maxConcurrentAgents: AGENT_SETTINGS_DEFAULT_CONCURRENCY },
  sandboxing: { isolationBackend: 'microVm', networkPolicy: 'allowlist', cpuCount: SANDBOX_DEFAULT_CPU,
    memoryBytes: SANDBOX_DEFAULT_MEMORY_BYTES, runtimeSeconds: SANDBOX_DEFAULT_RUNTIME_SECONDS, outputBytes: SANDBOX_DEFAULT_OUTPUT_BYTES },
  worktrees: { defaultParentTemplate: '', branchPrefix: '', pruneStaleOnOpen: false } }

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.getAppSettings.mockResolvedValue({ status: 'ok', data: compactSettings })
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
  commands.getStoreIdentity.mockResolvedValue({ status: 'ok', data: null })
  commands.getApplicationIdentity.mockResolvedValue({ status: 'ok', data: { name: 'GitVane', version: '1.0.0' } })
  commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: { tabs: [], activeTabId: null } })
  commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: { codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'microVm', fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null } })
})

describe('settings store', () => {
  it('defaults diff layout to unified and persists a toggle round trip', async () => {
    const settings = useSettingsStore()
    expect(settings.diffLayout).toBe('unified')
    expect(await settings.load()).toBe(true)
    expect(settings.diffLayout).toBe('unified')
    expect(await settings.setDiffLayout('split')).toBe(true)
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith(expect.objectContaining({ diffLayout: 'split' }))
    commands.getAppSettings.mockResolvedValueOnce({ status: 'ok', data: { ...compactSettings, diffLayout: 'split' } })
    expect(await settings.load()).toBe(true)
    expect(settings.diffLayout).toBe('split')
  })

  it('migrates the old review mode once after a durable save', async () => {
    const legacy = new Map([[LEGACY_REVIEW_DIFF_PREFERENCES_KEY, JSON.stringify({ mode: 'split' })]])
    const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
      getItem: (key: string) => legacy.get(key) ?? null,
      removeItem: (key: string) => { legacy.delete(key) },
    } })
    try {
      const settings = useSettingsStore()
      expect(await settings.load()).toBe(true)
      expect(settings.diffLayout).toBe('split')
      expect(commands.saveAppSettings).toHaveBeenCalledTimes(1)
      expect(legacy.size).toBe(0)
      expect(await settings.load()).toBe(true)
      expect(commands.saveAppSettings).toHaveBeenCalledTimes(1)
    } finally {
      if (original === undefined) delete (globalThis as { localStorage?: Storage }).localStorage
      else Object.defineProperty(globalThis, 'localStorage', original)
    }
  })

  it('retains the old review mode when its durable migration fails', async () => {
    const legacy = new Map([[LEGACY_REVIEW_DIFF_PREFERENCES_KEY, JSON.stringify({ mode: 'split' })]])
    const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
      getItem: (key: string) => legacy.get(key) ?? null,
      removeItem: (key: string) => { legacy.delete(key) },
    } })
    commands.saveAppSettings.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'disk full' } })
    try {
      const settings = useSettingsStore()
      expect(await settings.load()).toBe(true)
      expect(settings.diffLayout).toBe('unified')
      expect(legacy.size).toBeGreaterThan(0)
    } finally {
      if (original === undefined) delete (globalThis as { localStorage?: Storage }).localStorage
      else Object.defineProperty(globalThis, 'localStorage', original)
    }
  })
  it('persists bounded performance values and resets a row', async () => {
    const settings = useSettingsStore()
    await settings.load()
    expect(await settings.setPerformanceValue('graphPageSize', 1000)).toBe(true)
    expect(settings.settings.performance.graphPageSize).toBe(1000)
    expect(await settings.setPerformanceValue('graphPageSize', 0)).toBe(false)
    expect(await settings.resetPerformanceValue('graphPageSize')).toBe(true)
    expect(settings.settings.performance.graphPageSize).toBe(5000)
  })

  it('dismisses only the corrected settings validation failure', async () => {
    const settings = useSettingsStore()
    expect(await settings.setPerformanceValue('graphPageSize', 0)).toBe(false)
    expect(await settings.setSandboxLimit('cpuCount', SANDBOX_MAX_CPU + 1)).toBe(false)
    expect(useMessagesStore().items).toHaveLength(2)
    expect(await settings.setPerformanceValue('graphPageSize', 1000)).toBe(true)
    expect(useMessagesStore().items.map(item => item.key)).toEqual([
      SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric('sandboxing', 'cpuCount'),
    ])
  })

  it('persists, rejects a conflicting binding, and resets shortcuts', async () => {
    const settings = useSettingsStore()
    await settings.load()
    expect(await settings.setKeyboardBinding('repo-fetch', 'Mod+Alt+KeyY')).toBe(true)
    expect(settings.settings.keyboard.bindings['repo-fetch']).toBe('Mod+Alt+KeyY')
    expect(await settings.setKeyboardBinding('repo-pull', 'Mod+Alt+KeyY')).toBe(false)
    expect(await settings.resetKeyboardBinding('repo-fetch')).toBe(true)
    expect(settings.settings.keyboard.bindings['repo-fetch']).toBeUndefined()
    expect(await settings.setKeyboardBinding('repo-fetch', 'Mod+Alt+KeyY')).toBe(true)
    expect(await settings.resetKeyboardBindings()).toBe(true)
    expect(settings.settings.keyboard.bindings).toEqual({})
  })
  it('persists role CLIs and concurrency with runtime bounds', async () => {
    const settings = useSettingsStore()
    expect(await settings.setAgentCli('reviewerCli', 'claudeCode')).toBe(true)
    expect(await settings.setMaxConcurrentAgents(3)).toBe(true)
    expect(settings.settings.agents.reviewerCli).toBe('claudeCode')
    expect(settings.settings.agents.maxConcurrentAgents).toBe(3)
    expect(await settings.setMaxConcurrentAgents(AGENT_SETTINGS_MAX_CONCURRENCY + 1)).toBe(false)
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(2)
  })

  it('persists one default model per CLI and rejects invalid IDs', async () => {
    const settings = useSettingsStore()
    expect(await settings.setAgentModel('codexModel', 'gpt-4.1-mini')).toBe(true)
    expect(await settings.setAgentModel('claudeCodeModel', 'claude-sonnet-4')).toBe(true)
    expect(settings.settings.agents.codexModel).toBe('gpt-4.1-mini')
    expect(settings.settings.agents.claudeCodeModel).toBe('claude-sonnet-4')
    expect(await settings.setAgentModel('codexModel', '\u0000')).toBe(false)
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(2)
  })

  it('persists sandbox limits and reads effective state', async () => {
    const settings = useSettingsStore()
    expect(await settings.setAgentNetworkPolicy('off')).toBe(true)
    expect(await settings.setSandboxLimit('runtimeSeconds', 120)).toBe(true)
    expect(await settings.setSandboxLimit('cpuCount', SANDBOX_MAX_CPU + 1)).toBe(false)
    await settings.loadAgentStatus()
    expect(settings.settings.sandboxing.networkPolicy).toBe('off')
    expect(settings.settings.sandboxing.runtimeSeconds).toBe(120)
    expect(settings.agentStatus?.effectiveBackend).toBe('microVm')
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(2)
  })
  it('publishes typed local-task launch refusals in the message centre', async () => {
    const settings = useSettingsStore()
    const cases = [
      ['missingLaunchProfile', 'The selected agent CLI launch profile is unavailable.'],
      ['invalidGuestProtocol', 'The guest launch profile does not match the selected agent CLI.'],
      [{ launchPathDiscoveryFailed: 'timedOut' }, 'The selected agent CLI path could not be discovered.'],
      [{ launchExecutableUnreadable: 'notADirectory' }, 'The selected agent CLI cannot be read.'],
      ['missingGuestImage', 'The packaged guest image is unavailable.'],
    ] as const
    expect(cases).toHaveLength(5)
    for (const [reason, message] of cases) {
      commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
        codexInstalled: null, claudeCodeInstalled: null, effectiveBackend: null,
        fallbackReason: reason, mcpEndpointEnabled: false, mcpEndpointAddress: null,
      } })
      await settings.loadAgentStatus()
      expect(settings.agentStatus?.fallbackReason).toStrictEqual(reason)
      expect(useMessagesStore().items.filter(item => item.ownerKey === SETTINGS_TOAST_KEYS.agentStatus))
        .toMatchObject([{ key: SETTINGS_TOAST_KEYS.agentStatus, text: message, count: 1 }])
    }
  })
  it('uses the Rust default when a persisted font size is omitted', async () => {
    commands.getAppSettings.mockResolvedValueOnce({
      status: 'ok',
      data: { ...compactSettings, appearance: { ...compactSettings.appearance, fontSizePx: undefined } },
    })
    const settings = useSettingsStore()

    expect(await settings.load()).toBe(true)
    expect(settings.fontSizePx).toBe(DEFAULT_UI_FONT_SIZE_PX)
    expect(document.documentElement.style.getPropertyValue('--gc-ui-font-size')).toBe(`${DEFAULT_UI_FONT_SIZE_PX}px`)
  })

  it('persists interface scale, restores it on load, and rejects invalid values', async () => {
    const settings = useSettingsStore()
    expect(await settings.load()).toBe(true)
    expect(settings.interfaceScalePercent).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
    expect(await settings.setInterfaceScalePercent(150)).toBe(true)
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      appearance: expect.objectContaining({ scalePercent: 150 }),
    }))
    expect(document.documentElement.dataset.gcInterfaceScale).toBe('150')
    expect(document.documentElement.style.zoom).toBe('150%')
    for (const value of [MIN_INTERFACE_SCALE_PERCENT - 10, MIN_INTERFACE_SCALE_PERCENT + 5, MAX_INTERFACE_SCALE_PERCENT + 10]) {
      expect(await settings.setInterfaceScalePercent(value)).toBe(false)
    }
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(1)
    const persisted = JSON.parse(JSON.stringify(settings.settings))
    commands.getAppSettings.mockResolvedValueOnce({ status: 'ok', data: persisted })
    const restored = useSettingsStore(createPinia())
    expect(await restored.load()).toBe(true)
    expect(restored.interfaceScalePercent).toBe(150)
  })

  it('persists the latest requested scale after a pending settings save', async () => {
    const settings = useSettingsStore()
    await settings.load()
    let finishFirstSave!: (result: { status: 'ok'; data: null }) => void
    commands.saveAppSettings.mockImplementationOnce(() => new Promise(resolve => {
      finishFirstSave = resolve
    }))

    const pendingSave = settings.setTheme('light')
    await vi.waitFor(() => expect(commands.saveAppSettings).toHaveBeenCalledTimes(1))
    const zoomIn = settings.setInterfaceScalePercent(DEFAULT_INTERFACE_SCALE_PERCENT + INTERFACE_SCALE_STEP_PERCENT)
    const resetZoom = settings.setInterfaceScalePercent(DEFAULT_INTERFACE_SCALE_PERCENT)

    expect(settings.interfaceScalePercent).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
    finishFirstSave({ status: 'ok', data: null })
    expect(await Promise.all([pendingSave, zoomIn, resetZoom])).toEqual([true, true, true])
    const savedScales = commands.saveAppSettings.mock.calls.map(([value]) => value.appearance.scalePercent)

    expect(savedScales.slice(1)).toEqual([
      DEFAULT_INTERFACE_SCALE_PERCENT + INTERFACE_SCALE_STEP_PERCENT,
      DEFAULT_INTERFACE_SCALE_PERCENT,
    ])
    expect(settings.settings.appearance.scalePercent).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
  })

  it('rolls back a failed scale save before a later unrelated save', async () => {
    const settings = useSettingsStore()
    expect(await settings.load()).toBe(true)
    commands.saveAppSettings.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'disk full' } })

    expect(await settings.setInterfaceScalePercent(150)).toBe(false)
    expect(settings.settings.appearance.scalePercent ?? DEFAULT_INTERFACE_SCALE_PERCENT).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
    expect(settings.interfaceScalePercent).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
    expect(interfaceScalePercent()).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
    expect(document.documentElement.dataset.gcInterfaceScale).toBe(String(DEFAULT_INTERFACE_SCALE_PERCENT))
    expect(document.documentElement.style.zoom).toBe(`${DEFAULT_INTERFACE_SCALE_PERCENT}%`)
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
    expect(useMessagesStore().items).toContainEqual(expect.objectContaining({ severity: 'error', text: SETTINGS_COPY.saveFailed }))
    expect(useToastStore().items.length).toBeGreaterThan(0)
    expect(useToastStore().items).toContainEqual(expect.objectContaining({ kind: 'error', message: SETTINGS_COPY.saveFailed }))

    expect(await settings.setTheme('dark')).toBe(true)
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(2)
    const saved = commands.saveAppSettings.mock.calls[1][0]
    expect(saved.appearance.theme).toBe('dark')
    expect(saved.appearance.scalePercent ?? DEFAULT_INTERFACE_SCALE_PERCENT).toBe(DEFAULT_INTERFACE_SCALE_PERCENT)
  })

  it('loads persisted settings and applies the density to the document', async () => {
    const settings = useSettingsStore()
    expect(await settings.load()).toBe(true)
    expect(settings.density).toBe('compact')
    expect(settings.restoreSessionOnLaunch).toBe(true)
    expect(document.documentElement.dataset.gcDensity).toBe('compact')
    expect(settings.theme).toBe('system')
    expect(document.documentElement.dataset.gcThemePreference).toBe('system')
  })

  it('persists a theme change and updates the document attribute', async () => {
    const settings = useSettingsStore()
    await settings.load()
    expect(await settings.setTheme('light')).toBe(true)
    expect(commands.saveAppSettings).toHaveBeenCalledWith({
      ...resolvedSettings,
      appearance: { ...compactSettings.appearance, theme: 'light' },
    })
    expect(settings.theme).toBe('light')
    expect(document.documentElement.dataset.gcTheme).toBe('light')
  })

  it('restores accent, font size and content width after a fresh settings load', async () => {
    const settings = useSettingsStore()
    await settings.load()
    expect(await settings.setAccent('teal')).toBe(true)
    expect(await settings.setFontSizePx(18)).toBe(true)
    expect(await settings.setContentWidth('readable')).toBe(true)
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith({
      ...resolvedSettings,
      appearance: { ...compactSettings.appearance, accent: 'teal', fontSizePx: 18, contentWidth: 'readable' },
    })
    expect(document.documentElement.dataset.gcAccent).toBe('teal')
    expect(document.documentElement.dataset.gcContentWidth).toBe('readable')
    expect(document.documentElement.style.getPropertyValue('--gc-ui-font-size')).toBe('18px')

    commands.getAppSettings.mockResolvedValueOnce({ status: 'ok', data: JSON.parse(JSON.stringify(settings.settings)) })
    const fresh = useSettingsStore(createPinia())
    expect(await fresh.load()).toBe(true)
    expect(fresh.accent).toBe('teal')
    expect(fresh.fontSizePx).toBe(18)
    expect(fresh.contentWidth).toBe('readable')
  })

  it('persists all worktree defaults without changing other settings', async () => {
    const settings = useSettingsStore()
    expect(await settings.setWorktreeParentTemplate('/tmp/{repo}')).toBe(true)
    expect(await settings.setWorktreeBranchPrefix('task/')).toBe(true)
    expect(await settings.setWorktreePruneOnOpen(true)).toBe(true)
    expect(settings.settings.worktrees).toEqual({ defaultParentTemplate: '/tmp/{repo}', branchPrefix: 'task/', pruneStaleOnOpen: true })
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(3)
  })

  it('rejects out-of-range font sizes before writing settings', async () => {
    const settings = useSettingsStore()
    await settings.load()
    expect(await settings.setFontSizePx(11)).toBe(false)
    expect(await settings.setFontSizePx(19)).toBe(false)
    expect(commands.saveAppSettings).not.toHaveBeenCalled()
  })

  it('tracks system color preference changes while System is selected', async () => {
    const previous = Object.getOwnPropertyDescriptor(window, 'matchMedia')
    let listener: ((event: MediaQueryListEvent) => void) | undefined
    let matches = true
    Object.defineProperty(window, 'matchMedia', {
      configurable: true,
      value: () => ({
        get matches() { return matches },
        addEventListener: (_type: string, callback: EventListenerOrEventListenerObject) => {
          if (typeof callback === 'function') listener = callback as (event: MediaQueryListEvent) => void
        },
      }),
    })
    try {
      const settings = useSettingsStore()
      await settings.load()
      expect(document.documentElement.dataset.gcTheme).toBe('light')
      matches = false
      listener?.({ matches } as MediaQueryListEvent)
      expect(document.documentElement.dataset.gcTheme).toBe('dark')
      await settings.setTheme('dark')
      matches = true
      listener?.({ matches } as MediaQueryListEvent)
      expect(document.documentElement.dataset.gcTheme).toBe('dark')
    } finally {
      if (previous === undefined) delete (window as Partial<Window>).matchMedia
      else Object.defineProperty(window, 'matchMedia', previous)
    }
  })

  it('shares the result of a concurrent initial load', async () => {
    let resolveSettings: (result: unknown) => void = () => undefined
    commands.getAppSettings.mockReturnValueOnce(new Promise(resolve => { resolveSettings = resolve }))
    const settings = useSettingsStore()
    const loads = [settings.load(), settings.load()]
    await vi.waitFor(() => expect(commands.getAppSettings).toHaveBeenCalledTimes(1))

    resolveSettings({ status: 'ok', data: compactSettings })
    const results = await Promise.all(loads)

    expect(results.length).toBeGreaterThanOrEqual(2)
    expect(results).toEqual([true, true])
    expect(settings.loaded).toBe(true)
  })

  it('persists a density change immediately without a save control', async () => {
    const settings = useSettingsStore()
    await settings.load()
    expect(await settings.setDensity('comfortable')).toBe(true)
    expect(commands.saveAppSettings).toHaveBeenCalledWith({ ...resolvedSettings, appearance: { ...compactSettings.appearance, density: 'comfortable' } })
    expect(settings.error).toBeNull()
  })

  it('reverts the value and surfaces the failure when the store rejects the write', async () => {
    const settings = useSettingsStore()
    await settings.load()
    commands.saveAppSettings.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'disk full' } })
    expect(await settings.setRestoreSessionOnLaunch(false)).toBe(false)
    expect(settings.restoreSessionOnLaunch).toBe(true)
    expect(settings.error).toBe(SETTINGS_COPY.saveFailed)
    expect(useMessagesStore().items.filter(item => item.key === SETTINGS_TOAST_KEYS.save)).toHaveLength(1)
  })

  it('reports a load failure instead of silently defaulting', async () => {
    commands.getAppSettings.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'locked' } })
    const settings = useSettingsStore()
    expect(await settings.load()).toBe(false)
    expect(settings.loaded).toBe(false)
    expect(settings.error).toBe(SETTINGS_COPY.loadFailed)
    expect(useMessagesStore().items.filter(item => item.key === SETTINGS_TOAST_KEYS.load)).toHaveLength(1)
  })

  it('surfaces a rejected load promise instead of leaving the view loading', async () => {
    commands.getAppSettings.mockRejectedValue(new Error('bridge closed'))
    const settings = useSettingsStore()
    expect(await settings.load()).toBe(false)
    expect(settings.loading).toBe(false)
    expect(settings.error).toBe(SETTINGS_COPY.loadFailed)
  })

  it('surfaces a rejected identity promise instead of throwing out of the view', async () => {
    commands.getStoreIdentity.mockResolvedValue({ status: 'ok', data: null })
    commands.getApplicationIdentity.mockRejectedValue(new Error('no bundle'))
    const settings = useSettingsStore()
    await settings.loadIdentities()
    expect(settings.error).toBeNull()
    expect(useMessagesStore().items.filter(item => item.key === SETTINGS_TOAST_KEYS.identityRead)).toMatchObject([
      { text: SETTINGS_COPY.identityFailed },
    ])
  })

  it('keeps a session write count when an older session read resolves afterward', async () => {
    let resolveSession: (result: unknown) => void = () => undefined
    commands.getWorkspaceSession.mockReturnValueOnce(new Promise(resolve => { resolveSession = resolve }))
    const settings = useSettingsStore()
    const reading = settings.loadIdentities()
    await vi.waitFor(() => expect(commands.getWorkspaceSession).toHaveBeenCalledTimes(1))

    settings.setSavedWorkspaceTabCount(1)
    resolveSession({ status: 'ok', data: { tabs: [], activeTabId: null } })
    await reading

    expect(settings.savedWorkspaceTabCount).toBe(1)
  })

  it('clears only the session save failure after a successful session save', async () => {
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })
    const settings = useSettingsStore()
    const toasts = useToastStore()
    await settings.loadIdentities()

    settings.reportSessionError('restore')
    settings.reportSessionError('save')
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message).toBe(SETTINGS_COPY.sessionRestoreFailed)
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)?.message).toBe(SETTINGS_COPY.sessionReadFailed)
    expect(toasts.items.map(toast => toast.key)).toEqual([SETTINGS_TOAST_KEYS.sessionRead,
      SETTINGS_TOAST_KEYS.sessionRestore, SETTINGS_TOAST_KEYS.sessionSave])

    settings.setSavedWorkspaceTabCount(1)

    expect(settings.savedWorkspaceTabCount).toBe(1)
    expect(toasts.items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionSave)).toBe(false)
    expect(toasts.items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)).toBe(true)
    expect(toasts.items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(true)
    expect(useMessagesStore().items.some(item => item.key === SETTINGS_TOAST_KEYS.sessionSave)).toBe(false)
    expect(useMessagesStore().items.some(item => item.key === SETTINGS_TOAST_KEYS.sessionRestore)).toBe(true)
    expect(useMessagesStore().items.some(item => item.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(true)
  })

  it('keeps a persistence failure when a Settings session read succeeds', async () => {
    const settings = useSettingsStore()
    settings.reportSessionError('restore')

    await settings.loadIdentities()

    expect(settings.savedWorkspaceTabCount).toBe(0)
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(false)
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.action?.label).toBe(SETTINGS_COPY.retrySession)
  })

  it('retries a failed Settings session read without saving the empty workspace', async () => {
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })
    const settings = useSettingsStore()
    const toasts = useToastStore()
    await settings.loadIdentities()

    const readToast = toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)
    expect(settings.restoreSessionOnLaunch).toBe(false)
    expect(settings.savedWorkspaceTabCount).toBeNull()
    expect(readToast?.message).toBe(SETTINGS_COPY.sessionReadFailed)
    expect(readToast?.action?.label).toBe(SETTINGS_COPY.retrySessionRead)
    if (readToast === undefined) throw new Error('Missing saved-session read toast')
    await toasts.act(readToast.id)

    expect(commands.getWorkspaceSession).toHaveBeenCalledTimes(2)
    expect(commands.saveWorkspaceSession).not.toHaveBeenCalled()
    expect(settings.savedWorkspaceTabCount).toBe(0)
    expect(toasts.items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(false)
  })

  it('clears the saved tab count when a session refresh fails', async () => {
    const settings = useSettingsStore()
    await settings.loadIdentities()
    expect(settings.savedWorkspaceTabCount).toBe(0)
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })

    await settings.loadIdentities()

    expect(settings.savedWorkspaceTabCount).toBeNull()
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)?.message).toBe(SETTINGS_COPY.sessionReadFailed)
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)).toBe(false)
  })

  it.each(['error result', 'rejected promise'])('ignores a stale failed session read after a saved tab update (%s)', async failure => {
    let resolveSession: (result: unknown) => void = () => undefined
    let rejectSession: (reason?: unknown) => void = () => undefined
    commands.getWorkspaceSession.mockReturnValueOnce(new Promise((resolve, reject) => {
      resolveSession = resolve
      rejectSession = reject
    }))
    const settings = useSettingsStore()
    const reading = settings.loadIdentities()
    await vi.waitFor(() => expect(commands.getWorkspaceSession).toHaveBeenCalledTimes(1))

    settings.setSavedWorkspaceTabCount(1)
    if (failure === 'error result') {
      resolveSession({ status: 'error', error: { code: 'store', message: 'locked' } })
    } else {
      rejectSession(new Error('bridge closed'))
    }
    await reading

    expect(settings.savedWorkspaceTabCount).toBe(1)
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore || toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(false)
  })

  it('recreates dismissed save and session failure toasts for repeated failures', async () => {
    const settings = useSettingsStore()
    const toasts = useToastStore()
    await settings.load()
    commands.saveAppSettings.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'disk full' } })
    expect(await settings.setDensity('comfortable')).toBe(false)
    const firstSaveToast = toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.save)
    expect(firstSaveToast?.message).toBe(SETTINGS_COPY.saveFailed)
    if (firstSaveToast === undefined) throw new Error('Missing save failure toast')
    toasts.dismiss(firstSaveToast.id)
    expect(await settings.setDensity('comfortable')).toBe(false)
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.save)?.message).toBe(`${SETTINGS_COPY.saveFailed} (${MESSAGE_COPY.repeated(2)})`)
    settings.reportSessionError('restore')
    const firstSessionToast = toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)
    if (firstSessionToast === undefined) throw new Error('Missing session failure toast')
    toasts.dismiss(firstSessionToast.id)
    settings.reportSessionError('restore')
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message).toBe(`${SETTINGS_COPY.sessionRestoreFailed} (${MESSAGE_COPY.repeated(2)})`)
    const repeated = useMessagesStore().items.filter(item => item.key === SETTINGS_TOAST_KEYS.sessionRestore)
    expect(repeated).toHaveLength(1)
    expect(repeated[0]?.count).toBe(2)
    expect(repeated[0]?.identity.kind).toBe('message')
    expect(toasts.items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.journaled).toBe(true)
  })

  it('surfaces a rejected save promise and restores the previous value', async () => {
    const settings = useSettingsStore()
    await settings.load()
    commands.saveAppSettings.mockRejectedValue(new Error('bridge closed'))
    expect(await settings.setDensity('comfortable')).toBe(false)
    expect(settings.density).toBe('compact')
    expect(settings.saving).toBe(false)
    expect(settings.error).toBe(SETTINGS_COPY.saveFailed)
  })

  it('serializes concurrent writes so the later change is not lost to the earlier one', async () => {
    const settings = useSettingsStore()
    await settings.load()
    const writes: unknown[] = []
    commands.saveAppSettings.mockImplementation(async (next: unknown) => {
      writes.push(next)
      return { status: 'ok', data: null }
    })

    const [first, second] = await Promise.all([
      settings.setDensity('comfortable'),
      settings.setRestoreSessionOnLaunch(false),
    ])

    expect([first, second]).toEqual([true, true])
    expect(writes).toEqual([
      { ...resolvedSettings, appearance: { ...compactSettings.appearance, density: 'comfortable' } },
      { ...resolvedSettings, general: { restoreSessionOnLaunch: false }, appearance: { ...compactSettings.appearance, density: 'comfortable' } },
    ])
    expect(settings.settings).toEqual({ ...resolvedSettings, general: { restoreSessionOnLaunch: false }, appearance: { ...compactSettings.appearance, density: 'comfortable' } })
  })

  it('does not roll a failed write back over a newer settled value', async () => {
    const settings = useSettingsStore()
    await settings.load()
    commands.saveAppSettings.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'disk full' } })
    commands.saveAppSettings.mockResolvedValueOnce({ status: 'ok', data: null })

    const failing = settings.setDensity('comfortable')
    const succeeding = settings.setRestoreSessionOnLaunch(false)

    expect(await failing).toBe(false)
    expect(await succeeding).toBe(true)
    expect(settings.restoreSessionOnLaunch).toBe(false)
    expect(settings.error).toBeNull()
  })
})
