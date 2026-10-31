import { defineStore } from 'pinia'

import { defaultDependencyInsightSettings } from '@/constants/dependencyInsights'
import { DEFAULT_DIFF_LAYOUT, LEGACY_REVIEW_DIFF_PREFERENCES_KEY } from '@/constants/diffLayout'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import { defaultReviewOrderRules } from '@/constants/reviewOrder'
import { KEYBOARD_BINDING_COPY, KEYBOARD_SHORTCUTS, keyboardBindingConflict, setActiveKeyboardBindings, validKeyboardChord } from '@/constants/keyboardShortcuts'
import { DEFAULT_PERFORMANCE_SETTINGS, PERFORMANCE_FIELDS } from '@/constants/performance'
import type { PerformanceKey } from '@/constants/performance'
import { ACCENT_DOCUMENT_ATTRIBUTE, AGENT_MODEL_MAX_BYTES, AGENT_SETTINGS_DEFAULT_CONCURRENCY, AGENT_SETTINGS_MAX_CONCURRENCY, AGENT_SETTINGS_MIN_CONCURRENCY, AGENT_SETTINGS_COPY, CONTENT_WIDTH_DOCUMENT_ATTRIBUTE, DEFAULT_INTERFACE_SCALE_PERCENT, DEFAULT_UI_FONT_SIZE_PX, DENSITY_DOCUMENT_ATTRIBUTE, FIRST_PERSIST_GENERATION, FIRST_SESSION_COUNT_SEQUENCE, INTERFACE_SCALE_STEP_PERCENT, MAX_INTERFACE_SCALE_PERCENT, MAX_UI_FONT_SIZE_PX, MIN_INTERFACE_SCALE_PERCENT, MIN_UI_FONT_SIZE_PX, NUMERIC_SETTING_COPY, SANDBOX_DEFAULT_CPU, SANDBOX_DEFAULT_MEMORY_BYTES, SANDBOX_DEFAULT_OUTPUT_BYTES, SANDBOX_DEFAULT_RUNTIME_SECONDS, SANDBOX_MAX_CPU, SANDBOX_MAX_MEMORY_BYTES, SANDBOX_MAX_OUTPUT_BYTES, SANDBOX_MAX_RUNTIME_SECONDS, SANDBOX_MIN_CPU, SANDBOX_MIN_MEMORY_BYTES, SANDBOX_MIN_OUTPUT_BYTES, SANDBOX_MIN_RUNTIME_SECONDS, SETTINGS_COPY, SETTINGS_TOAST_KEYS, SETTINGS_VALIDATION_MESSAGE_IDENTITY, THEME_DOCUMENT_ATTRIBUTE, THEME_PREFERENCE_DOCUMENT_ATTRIBUTE, sandboxFallbackReason, UI_FONT_OFFSET_TOKEN, UI_FONT_SIZE_TOKEN } from '@/constants/settings'
import type { AgentSettingsStatus, AppSettings, ApplicationIdentity, AppearanceTheme, BranchIntegrationDefault, StoreIdentity, SurfaceDensity, WorkspaceSession } from '@/types/generated/bindings'
import { commands } from '@/api/ipcCommands'
import { useToastStore } from '@/stores/toasts'
import { readStoredJson } from '@/utils/storedJson'
import { applyInterfaceScale } from '@/composables/interfaceScale'
import { useMessagesStore } from '@/stores/messages'
import { MESSAGE_COPY } from '@/constants/messages'
import { errorMessage } from '@/utils/ipcError'
import { LOCAL_PULL_REQUEST_SESSION_PREFIX, localPullRequestIdFromSurface } from '@/constants/localPullRequests'

export type ResolvedAppSettings = AppSettings & { diffLayout: DiffMode; agents: NonNullable<AppSettings['agents']> & { codexModel: string | null; claudeCodeModel: string | null } } & Required<Pick<AppSettings, 'performance' | 'keyboard' | 'sandboxing' | 'worktrees'>>

interface SettingsStoreState {
  settings: ResolvedAppSettings
  store: StoreIdentity | null
  application: ApplicationIdentity | null
  agentStatus: AgentSettingsStatus | null
  agentStatusLoading: boolean
  loaded: boolean
  loading: boolean
  saving: boolean
  persistGeneration: number
  error: string | null
  savedWorkspaceTabCount: number | null
  savedWorkspaceTabSequence: number
  interfaceScaleTargetPercent: number
}

let persistChain: Promise<unknown> = Promise.resolve()
const settingsLoads = new WeakMap<object, Promise<boolean>>()
let systemThemeQuery: MediaQueryList | null = null

function sessionFailureDetail(reason: unknown): string | undefined {
  if (typeof reason === 'string' && reason.trim().length > 0) return reason
  return errorMessage(reason, null) ?? undefined
}

function defaultSettings(): ResolvedAppSettings {
  return {
    general: { restoreSessionOnLaunch: false },
    appearance: { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: DEFAULT_UI_FONT_SIZE_PX, scalePercent: DEFAULT_INTERFACE_SCALE_PERCENT, contentWidth: 'fluid' },
    diffLayout: DEFAULT_DIFF_LAYOUT,
    reviewOrder: defaultReviewOrderRules(),
    dependencyInsights: defaultDependencyInsightSettings(),
    branchIntegration: { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: true },
    performance: { ...DEFAULT_PERFORMANCE_SETTINGS },
    keyboard: { bindings: {} },
    agents: { reviewerCli: 'codex', featureCli: 'codex', conflictCli: 'codex', codexModel: null, claudeCodeModel: null, maxConcurrentAgents: AGENT_SETTINGS_DEFAULT_CONCURRENCY },
    sandboxing: { isolationBackend: 'microVm', networkPolicy: 'allowlist', cpuCount: SANDBOX_DEFAULT_CPU, memoryBytes: SANDBOX_DEFAULT_MEMORY_BYTES, runtimeSeconds: SANDBOX_DEFAULT_RUNTIME_SECONDS, outputBytes: SANDBOX_DEFAULT_OUTPUT_BYTES },
    worktrees: { defaultParentTemplate: '', branchPrefix: '', pruneStaleOnOpen: false },
  }
}

function resolveSettings(settings: AppSettings): ResolvedAppSettings {
  const defaults = defaultSettings()
  return {
    ...settings,
    diffLayout: (settings as AppSettings & { diffLayout?: DiffMode }).diffLayout ?? defaults.diffLayout,
    performance: settings.performance ?? defaults.performance,
    keyboard: settings.keyboard ?? defaults.keyboard,
    agents: { ...defaults.agents, ...(settings.agents ?? {}) },
    sandboxing: settings.sandboxing ?? defaults.sandboxing,
    worktrees: settings.worktrees ?? defaults.worktrees,
  }
}

function applyDensity(density: SurfaceDensity): void {
  if (typeof document === 'undefined') return
  document.documentElement.dataset[DENSITY_DOCUMENT_ATTRIBUTE] = density
}

function applyTheme(theme: AppearanceTheme): void {
  if (typeof document === 'undefined') return
  const root = document.documentElement
  root.dataset[THEME_PREFERENCE_DOCUMENT_ATTRIBUTE] = theme
  if (systemThemeQuery === null && typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    systemThemeQuery = window.matchMedia('(prefers-color-scheme: light)')
    systemThemeQuery.addEventListener('change', () => {
      if (root.dataset[THEME_PREFERENCE_DOCUMENT_ATTRIBUTE] === 'system') {
        root.dataset[THEME_DOCUMENT_ATTRIBUTE] = systemThemeQuery?.matches ? 'light' : 'dark'
      }
    })
  }
  root.dataset[THEME_DOCUMENT_ATTRIBUTE] = theme === 'system'
    ? systemThemeQuery?.matches ? 'light' : 'dark'
    : theme
}

function applyAppearance(appearance: AppSettings['appearance'], scalePercent: number): void {
  applyDensity(appearance.density)
  applyTheme(appearance.theme)
  if (typeof document === 'undefined') return
  const root = document.documentElement
  root.dataset[ACCENT_DOCUMENT_ATTRIBUTE] = appearance.accent
  root.dataset[CONTENT_WIDTH_DOCUMENT_ATTRIBUTE] = appearance.contentWidth
  applyInterfaceScale(scalePercent)
  const fontSizePx = appearance.fontSizePx ?? DEFAULT_UI_FONT_SIZE_PX
  root.style.setProperty(UI_FONT_SIZE_TOKEN, `${fontSizePx}px`)
  root.style.setProperty(UI_FONT_OFFSET_TOKEN, `${fontSizePx - DEFAULT_UI_FONT_SIZE_PX}px`)
}

export const useSettingsStore = defineStore('settings', {
  state: (): SettingsStoreState => ({
    settings: defaultSettings(),
    store: null,
    application: null,
    agentStatus: null,
    agentStatusLoading: false,
    loaded: false,
    loading: false,
    saving: false,
    persistGeneration: FIRST_PERSIST_GENERATION,
    error: null,
    savedWorkspaceTabCount: null,
    savedWorkspaceTabSequence: FIRST_SESSION_COUNT_SEQUENCE,
    interfaceScaleTargetPercent: DEFAULT_INTERFACE_SCALE_PERCENT,
  }),
  getters: {
    density(state): SurfaceDensity {
      return state.settings.appearance.density
    },
    theme(state): AppearanceTheme {
      return state.settings.appearance.theme
    },
    accent(state): AppSettings['appearance']['accent'] {
      return state.settings.appearance.accent
    },
    fontSizePx(state): number {
      return state.settings.appearance.fontSizePx ?? DEFAULT_UI_FONT_SIZE_PX
    },
    interfaceScalePercent(state): number {
      return state.interfaceScaleTargetPercent
    },
    contentWidth(state): AppSettings['appearance']['contentWidth'] {
      return state.settings.appearance.contentWidth
    },
    diffLayout(state): DiffMode {
      return state.settings.diffLayout
    },
    restoreSessionOnLaunch(state): boolean {
      return state.settings.general.restoreSessionOnLaunch
    },
    busy(state): boolean {
      return state.loading || state.saving
    },
  },
  actions: {
    async saveWorkspaceSession(snapshot: WorkspaceSession): Promise<boolean> {
      try {
        const result = await commands.saveWorkspaceSession(snapshot)
        if (result.status === 'error') {
          this.reportSessionError('save', result.error.message)
          return false
        }
      } catch (reason: unknown) {
        this.reportSessionError('save', sessionFailureDetail(reason))
        return false
      }
      this.setSavedWorkspaceTabCount(snapshot.tabs.length)
      return true
    },
    async readWorkspaceSession(maxAttempts: number): Promise<WorkspaceSession | null | undefined> {
      let detail: string | undefined
      for (let attempt = 0; attempt < maxAttempts; attempt += 1) {
        try {
          const result = await commands.getWorkspaceSession()
          if (result.status === 'ok') return result.data
          detail = result.error.message
        } catch (reason: unknown) {
          detail = sessionFailureDetail(reason)
        }
      }
      this.reportSessionError('restore', detail)
      return undefined
    },
    validateWorkspaceSession(session: WorkspaceSession): boolean {
      const invalid = session.tabs.some(tab => {
        const localReviewId = localPullRequestIdFromSurface(tab.surface)
        const hasRepository = tab.repositoryPath !== null && tab.repositoryPath !== undefined
        if (tab.surface.startsWith(LOCAL_PULL_REQUEST_SESSION_PREFIX)) {
          return localReviewId === null || !hasRepository || tab.review != null
        }
        return hasRepository === (tab.review != null)
      })
      if (invalid) this.reportSessionError('restore', SETTINGS_COPY.sessionInvalid)
      return !invalid
    },
    completeSessionRestoration(available: boolean, reason: string): void {
      if (available) this.clearSessionError('restore')
      else this.reportSessionError('restore', reason)
    },
    publishAgentStatusFailure(): void {
      const messages = useMessagesStore()
      messages.dismissKey(SETTINGS_TOAST_KEYS.agentStatus)
      messages.add({ key: SETTINGS_TOAST_KEYS.agentStatus, severity: 'error',
        source: SETTINGS_COPY.title, text: AGENT_SETTINGS_COPY.statusFailed })
    },
    publishIdentityFailure(message: string): void {
      useMessagesStore().add({ key: SETTINGS_TOAST_KEYS.identityRead, severity: 'error',
        source: SETTINGS_COPY.title, text: message })
    },
    rejectNumericSetting(section: 'performance' | 'sandboxing', key: string): void {
      useMessagesStore().add({ key: SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric(section, key),
        severity: 'error', source: SETTINGS_COPY.title, text: NUMERIC_SETTING_COPY.invalid })
    },
    acceptNumericSetting(section: 'performance' | 'sandboxing', key: string): void {
      useMessagesStore().dismissKey(SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric(section, key))
    },
    async loadAgentStatus(): Promise<void> {
      const toasts = useToastStore()
      this.agentStatusLoading = true
      try {
        const result = await commands.getAgentSettingsStatus()
        if (result.status === 'error') throw result.error
        this.agentStatus = result.data
        const reason = result.data.fallbackReason
        const messages = useMessagesStore()
        messages.dismissKey(SETTINGS_TOAST_KEYS.agentStatus)
        if (reason === 'missingLaunchProfile' || reason === 'invalidGuestProtocol') {
          messages.add({ key: SETTINGS_TOAST_KEYS.agentStatus, severity: 'error',
            source: SETTINGS_COPY.title, text: sandboxFallbackReason(reason) ?? AGENT_SETTINGS_COPY.statusFailed }, { toast: false })
        }
        toasts.remove(SETTINGS_TOAST_KEYS.agentStatus)
      } catch {
        this.agentStatus = null
        this.publishAgentStatusFailure()
      } finally {
        this.agentStatusLoading = false
      }
    },
    setAgentCli(role: 'reviewerCli' | 'featureCli' | 'conflictCli', cli: ResolvedAppSettings['agents']['reviewerCli']): Promise<boolean> {
      return this.persist(current => ({ ...current, agents: { ...current.agents, [role]: cli } }))
    },
    setAgentModel(cli: 'codexModel' | 'claudeCodeModel', value: string): Promise<boolean> {
      const model = value.trim()
      const key = `${SETTINGS_VALIDATION_MESSAGE_IDENTITY.agents}:${cli}`
      if (new TextEncoder().encode(model).length > AGENT_MODEL_MAX_BYTES || [...model].some(char => /[\p{Cc}\p{Cf}]/u.test(char))) {
        useMessagesStore().add({ key, severity: 'error', source: SETTINGS_COPY.title, text: AGENT_SETTINGS_COPY.invalidModel })
        return Promise.resolve(false)
      }
      return this.persist(current => ({ ...current, agents: { ...current.agents, [cli]: model || null } }))
        .then(saved => { if (saved) useMessagesStore().dismissKey(key); return saved })
    },
    setMaxConcurrentAgents(value: number): Promise<boolean> {
      const key = SETTINGS_VALIDATION_MESSAGE_IDENTITY.agents
      if (!Number.isInteger(value) || value < AGENT_SETTINGS_MIN_CONCURRENCY || value > AGENT_SETTINGS_MAX_CONCURRENCY) {
        useMessagesStore().add({ key: SETTINGS_VALIDATION_MESSAGE_IDENTITY.agents, severity: 'error',
          source: SETTINGS_COPY.title, text: AGENT_SETTINGS_COPY.invalidValue })
        return Promise.resolve(false)
      }
      return this.persist(current => ({ ...current, agents: { ...current.agents, maxConcurrentAgents: value } }))
        .then(saved => { if (saved) useMessagesStore().dismissKey(key); return saved })
    },
    setAgentNetworkPolicy(value: ResolvedAppSettings['sandboxing']['networkPolicy']): Promise<boolean> {
      return this.persist(current => ({ ...current, sandboxing: { ...current.sandboxing, networkPolicy: value } }))
    },
    setSandboxLimit(key: 'cpuCount' | 'memoryBytes' | 'runtimeSeconds' | 'outputBytes', value: number): Promise<boolean> {
      const failureKey = SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric('sandboxing', key)
      const bounds = {
        cpuCount: [SANDBOX_MIN_CPU, SANDBOX_MAX_CPU],
        memoryBytes: [SANDBOX_MIN_MEMORY_BYTES, SANDBOX_MAX_MEMORY_BYTES],
        runtimeSeconds: [SANDBOX_MIN_RUNTIME_SECONDS, SANDBOX_MAX_RUNTIME_SECONDS],
        outputBytes: [SANDBOX_MIN_OUTPUT_BYTES, SANDBOX_MAX_OUTPUT_BYTES],
      } as const
      const [minimum, maximum] = bounds[key]
      if (!Number.isSafeInteger(value) || value < minimum || value > maximum) {
        this.rejectNumericSetting('sandboxing', key)
        return Promise.resolve(false)
      }
      return this.persist(current => ({ ...current, sandboxing: { ...current.sandboxing, [key]: value } }))
        .then(saved => { if (saved) useMessagesStore().dismissKey(failureKey); return saved })
    },
    initializeAppearance(): void {
      applyAppearance(this.settings.appearance, this.interfaceScaleTargetPercent)
    },
    load(): Promise<boolean> {
      const inFlight = settingsLoads.get(this)
      if (inFlight !== undefined) return inFlight
      const messages = useMessagesStore()
      const toasts = useToastStore()
      this.loading = true
      const request = Promise.resolve().then(async () => {
        try {
          const result = await commands.getAppSettings()
          if (result.status === 'error') {
            this.error = SETTINGS_COPY.loadFailed
            messages.add({ key: SETTINGS_TOAST_KEYS.load, severity: 'error',
              source: SETTINGS_COPY.title, text: SETTINGS_COPY.loadFailed })
            return false
          }
          const resolved = resolveSettings(result.data)
          setActiveKeyboardBindings(resolved.keyboard.bindings)
          this.settings = resolved
          this.interfaceScaleTargetPercent = resolved.appearance.scalePercent ?? DEFAULT_INTERFACE_SCALE_PERCENT
          this.loaded = true
          this.error = null
          messages.dismissKey(SETTINGS_TOAST_KEYS.load)
          toasts.remove(SETTINGS_TOAST_KEYS.load)
          applyAppearance(this.settings.appearance, this.interfaceScaleTargetPercent)
          await this.migrateReviewDiffLayout()
          return true
        } catch {
          this.error = SETTINGS_COPY.loadFailed
          messages.add({ key: SETTINGS_TOAST_KEYS.load, severity: 'error',
            source: SETTINGS_COPY.title, text: SETTINGS_COPY.loadFailed })
          return false
        }
      })
      const tracked = request.finally(() => {
        this.loading = false
        settingsLoads.delete(this)
      })
      settingsLoads.set(this, tracked)
      return tracked
    },
    async loadIdentities(): Promise<void> {
      const toasts = useToastStore()
      const [store, application] = await Promise.allSettled([
        commands.getStoreIdentity(),
        commands.getApplicationIdentity(),
      ])
      const identityErrors: string[] = []
      if (store.status === 'rejected' || store.value.status === 'error') {
        this.store = null
        identityErrors.push(SETTINGS_COPY.storeFailed)
      } else this.store = store.value.data
      if (application.status === 'rejected' || application.value.status === 'error') {
        this.application = null
        identityErrors.push(SETTINGS_COPY.identityFailed)
      } else this.application = application.value.data
      if (identityErrors.length === 0) {
        useMessagesStore().dismissKey(SETTINGS_TOAST_KEYS.identityRead)
        toasts.remove(SETTINGS_TOAST_KEYS.identityRead)
      }
      else {
        const message = identityErrors.join(' ')
        this.publishIdentityFailure(message)
      }
      await this.loadSavedSession()
    },
    async loadSavedSession(): Promise<void> {
      const sessionSequence = ++this.savedWorkspaceTabSequence
      try {
        const session = await commands.getWorkspaceSession()
        if (sessionSequence !== this.savedWorkspaceTabSequence) return
        if (session.status === 'error') {
          this.savedWorkspaceTabCount = null
          this.publishSessionReadFailure()
        } else {
          this.savedWorkspaceTabCount = session.data?.tabs.length ?? 0
          this.clearSessionReadError()
        }
      } catch {
        if (sessionSequence === this.savedWorkspaceTabSequence) {
          this.savedWorkspaceTabCount = null
          this.publishSessionReadFailure()
        }
      }
    },
    async writeSettings(next: ResolvedAppSettings): Promise<boolean> {
      const previous = this.settings
      const generation = ++this.persistGeneration
      this.settings = next
      setActiveKeyboardBindings(next.keyboard.bindings)
      applyAppearance(next.appearance, this.interfaceScaleTargetPercent)
      this.saving = true
      const toasts = useToastStore()
      try {
        const result = await commands.saveAppSettings(next)
        if (result.status === 'error') {
          this.publishSettingsFailure(generation, previous, next, SETTINGS_COPY.saveFailed)
          return false
        }
        this.error = null
        useMessagesStore().dismissKey(SETTINGS_TOAST_KEYS.save)
        toasts.remove(SETTINGS_TOAST_KEYS.save)
        return true
      } catch {
        this.publishSettingsFailure(generation, previous, next, SETTINGS_COPY.saveFailed)
        return false
      } finally {
        this.saving = false
      }
    },
    publishSettingsFailure(generation: number, previous: ResolvedAppSettings, attempted: ResolvedAppSettings, message: string): void {
      this.error = message
      useMessagesStore().add({ key: SETTINGS_TOAST_KEYS.save, severity: 'error', source: SETTINGS_COPY.title, text: message })
      if (generation !== this.persistGeneration) return
      this.settings = previous
      setActiveKeyboardBindings(previous.keyboard.bindings)
      const attemptedScale = attempted.appearance.scalePercent ?? DEFAULT_INTERFACE_SCALE_PERCENT
      const previousScale = previous.appearance.scalePercent ?? DEFAULT_INTERFACE_SCALE_PERCENT
      if (attemptedScale !== previousScale && this.interfaceScaleTargetPercent === attemptedScale) {
        this.interfaceScaleTargetPercent = previousScale
      }
      applyAppearance(previous.appearance, this.interfaceScaleTargetPercent)
    },
    persist(mutate: (current: ResolvedAppSettings) => ResolvedAppSettings): Promise<boolean> {
      const queued = persistChain.then(() => this.writeSettings(mutate(this.settings)))
      persistChain = queued.then(
        () => undefined,
        () => undefined,
      )
      return queued
    },
    async migrateReviewDiffLayout(): Promise<void> {
      const legacy = readStoredJson(LEGACY_REVIEW_DIFF_PREFERENCES_KEY,
        (value): value is { mode: DiffMode } => typeof value === 'object' && value !== null
          && 'mode' in value && (value.mode === 'unified' || value.mode === 'split'))
      if (legacy === null) return
      if (this.diffLayout === DEFAULT_DIFF_LAYOUT && legacy.mode !== DEFAULT_DIFF_LAYOUT) {
        if (!await this.setDiffLayout(legacy.mode)) return
      }
      try {
        globalThis.localStorage.removeItem(LEGACY_REVIEW_DIFF_PREFERENCES_KEY)
        useMessagesStore().dismissKey(SETTINGS_TOAST_KEYS.save)
      } catch {
        useMessagesStore().add({ key: SETTINGS_TOAST_KEYS.save, severity: 'error',
          source: SETTINGS_COPY.title, text: SETTINGS_COPY.saveFailed })
      }
    },
    setDiffLayout(diffLayout: DiffMode): Promise<boolean> {
      return this.persist(current => ({ ...current, diffLayout }))
    },
    setWorktreeParentTemplate(defaultParentTemplate: string): Promise<boolean> {
      return this.persist(current => ({ ...current, worktrees: { ...current.worktrees, defaultParentTemplate } }))
    },
    setWorktreeBranchPrefix(branchPrefix: string): Promise<boolean> {
      return this.persist(current => ({ ...current, worktrees: { ...current.worktrees, branchPrefix } }))
    },
    setWorktreePruneOnOpen(pruneStaleOnOpen: boolean): Promise<boolean> {
      return this.persist(current => ({ ...current, worktrees: { ...current.worktrees, pruneStaleOnOpen } }))
    },
    setDependencyOnlineScan(onlineScanEnabled: boolean): Promise<boolean> {
      return this.persist(current => ({
        ...current,
        dependencyInsights: { ...current.dependencyInsights, onlineScanEnabled, offlineOnly: !onlineScanEnabled },
      }))
    },
    setDensity(density: SurfaceDensity): Promise<boolean> {
      return this.persist((current) => ({ ...current, appearance: { ...current.appearance, density } }))
    },
    setTheme(theme: AppearanceTheme): Promise<boolean> {
      return this.persist((current) => ({ ...current, appearance: { ...current.appearance, theme } }))
    },
    setAccent(accent: AppSettings['appearance']['accent']): Promise<boolean> {
      return this.persist(current => ({ ...current, appearance: { ...current.appearance, accent } }))
    },
    setFontSizePx(fontSizePx: number): Promise<boolean> {
      if (!Number.isInteger(fontSizePx) || fontSizePx < MIN_UI_FONT_SIZE_PX || fontSizePx > MAX_UI_FONT_SIZE_PX) return Promise.resolve(false)
      return this.persist(current => ({ ...current, appearance: { ...current.appearance, fontSizePx } }))
    },
    setInterfaceScalePercent(scalePercent: number): Promise<boolean> {
      if (!this.loaded) return Promise.resolve(false)
      if (!Number.isInteger(scalePercent) || scalePercent < MIN_INTERFACE_SCALE_PERCENT || scalePercent > MAX_INTERFACE_SCALE_PERCENT
        || (scalePercent - MIN_INTERFACE_SCALE_PERCENT) % INTERFACE_SCALE_STEP_PERCENT !== 0) return Promise.resolve(false)
      if (scalePercent === this.interfaceScaleTargetPercent) return Promise.resolve(true)
      this.interfaceScaleTargetPercent = scalePercent
      applyInterfaceScale(scalePercent)
      return this.persist(current => ({ ...current, appearance: { ...current.appearance, scalePercent } }))
    },
    setContentWidth(contentWidth: AppSettings['appearance']['contentWidth']): Promise<boolean> {
      return this.persist(current => ({ ...current, appearance: { ...current.appearance, contentWidth } }))
    },
    setPerformanceValue(key: PerformanceKey, value: number): Promise<boolean> {
      const failureKey = SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric('performance', key)
      const field = PERFORMANCE_FIELDS.find(candidate => candidate.key === key)
      if (field === undefined || !Number.isSafeInteger(value) || value < field.min || value > field.max) {
        this.rejectNumericSetting('performance', key)
        return Promise.resolve(false)
      }
      return this.persist(current => ({ ...current, performance: { ...current.performance, [key]: value } }))
        .then(saved => { if (saved) useMessagesStore().dismissKey(failureKey); return saved })
    },
    resetPerformanceValue(key: PerformanceKey): Promise<boolean> {
      const field = PERFORMANCE_FIELDS.find(candidate => candidate.key === key)
      if (field === undefined) return Promise.resolve(false)
      return this.setPerformanceValue(key, field.defaultValue)
    },
    setKeyboardBinding(id: string, chord: string): Promise<boolean> {
      const failureKey = SETTINGS_VALIDATION_MESSAGE_IDENTITY.keyboard(id)
      if (!KEYBOARD_SHORTCUTS.some(shortcut => shortcut.id === id) || !validKeyboardChord(chord)) {
        useMessagesStore().add({ key: SETTINGS_VALIDATION_MESSAGE_IDENTITY.keyboard(id), severity: 'error',
          source: SETTINGS_COPY.title, text: KEYBOARD_BINDING_COPY.unknown })
        return Promise.resolve(false)
      }
      const conflict = keyboardBindingConflict(id, chord, this.settings.keyboard.bindings)
      if (conflict !== null) {
        useMessagesStore().add({ key: SETTINGS_VALIDATION_MESSAGE_IDENTITY.keyboard(id), severity: 'error',
          source: SETTINGS_COPY.title, text: conflict })
        return Promise.resolve(false)
      }
      return this.persist(current => ({ ...current, keyboard: { bindings: { ...current.keyboard.bindings, [id]: chord } } }))
        .then(saved => { if (saved) useMessagesStore().dismissKey(failureKey); return saved })
    },
    resetKeyboardBinding(id: string): Promise<boolean> {
      if (!KEYBOARD_SHORTCUTS.some(shortcut => shortcut.id === id)) return Promise.resolve(false)
      return this.persist(current => {
        const bindings = { ...current.keyboard.bindings }
        delete bindings[id]
        return { ...current, keyboard: { bindings } }
      })
    },
    resetKeyboardBindings(): Promise<boolean> {
      return this.persist(current => ({ ...current, keyboard: { bindings: {} } }))
    },
    setRestoreSessionOnLaunch(restoreSessionOnLaunch: boolean): Promise<boolean> {
      return this.persist((current) => ({ ...current, general: { ...current.general, restoreSessionOnLaunch } }))
    },
    setSavedWorkspaceTabCount(count: number): void {
      this.savedWorkspaceTabSequence += 1
      this.savedWorkspaceTabCount = count
      this.clearSessionError('save')
    },
    setBranchIntegrationDefault(defaultOperation: BranchIntegrationDefault): Promise<boolean> {
      return this.persist(current => ({ ...current, branchIntegration: { ...current.branchIntegration, defaultOperation } }))
    },
    setBranchIntegrationChoiceMenu(showChoiceMenu: boolean): Promise<boolean> {
      return this.persist(current => ({ ...current, branchIntegration: { ...current.branchIntegration, showChoiceMenu } }))
    },
    reportSessionError(operation: 'save' | 'restore', detail?: string): void {
      const saving = operation === 'save'
      const message = saving ? SETTINGS_COPY.sessionSaveFailed : SETTINGS_COPY.sessionRestoreFailed
      const key = saving ? SETTINGS_TOAST_KEYS.sessionSave : SETTINGS_TOAST_KEYS.sessionRestore
      const action = {
        label: SETTINGS_COPY.retrySession,
        identity: key,
        run: async () => {
          const persistence = await import('@/composables/useSessionPersistence')
          await persistence.retrySessionPersistence()
        },
      }
      const messages = useMessagesStore()
      const previous = messages.items.find(item => item.key === key)
      messages.add({ key, severity: 'error',
        source: saving ? SETTINGS_COPY.sessionSaveSource : SETTINGS_COPY.sessionRestoreSource,
        text: message, detail, action }, { toast: false })
      useToastStore().show({
        key,
        kind: 'error',
        message: previous === undefined ? message : `${message} (${MESSAGE_COPY.repeated(previous.count)})`,
        journaled: true,
        source: saving ? SETTINGS_COPY.sessionSaveSource : SETTINGS_COPY.sessionRestoreSource,
        details: detail,
        action,
      })
    },
    clearSessionError(operation: 'save' | 'restore'): void {
      const key = operation === 'save' ? SETTINGS_TOAST_KEYS.sessionSave : SETTINGS_TOAST_KEYS.sessionRestore
      useMessagesStore().dismissKey(key)
      useToastStore().remove(key)
    },
    publishSessionReadFailure(): void {
      useMessagesStore().add({
        key: SETTINGS_TOAST_KEYS.sessionRead, severity: 'error',
        source: SETTINGS_COPY.title, text: SETTINGS_COPY.sessionReadFailed,
        action: {
          label: SETTINGS_COPY.retrySessionRead,
          identity: SETTINGS_TOAST_KEYS.sessionRead,
          run: async () => { await this.loadSavedSession() },
        },
      })
    },
    clearSessionReadError(): void {
      useMessagesStore().dismissKey(SETTINGS_TOAST_KEYS.sessionRead)
      useToastStore().remove(SETTINGS_TOAST_KEYS.sessionRead)
    },
    dismissError(): void {
      this.$patch({ error: null })
      useToastStore().remove(SETTINGS_TOAST_KEYS.load)
      useToastStore().remove(SETTINGS_TOAST_KEYS.save)
    },
  },
})
