import { defineStore } from 'pinia'

import { defaultDependencyInsightSettings } from '@/constants/dependencyInsights'
import { defaultReviewOrderRules } from '@/constants/reviewOrder'
import { DENSITY_DOCUMENT_ATTRIBUTE, FIRST_PERSIST_GENERATION, FIRST_SESSION_COUNT_SEQUENCE, SETTINGS_COPY, SETTINGS_TOAST_KEYS, THEME_DOCUMENT_ATTRIBUTE, THEME_PREFERENCE_DOCUMENT_ATTRIBUTE } from '@/constants/settings'
import type { AppSettings, ApplicationIdentity, AppearanceTheme, BranchIntegrationDefault, StoreIdentity, SurfaceDensity } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'
import { useToastStore } from '@/stores/toasts'

interface SettingsStoreState {
  settings: AppSettings
  store: StoreIdentity | null
  application: ApplicationIdentity | null
  loaded: boolean
  loading: boolean
  saving: boolean
  persistGeneration: number
  error: string | null
  identityError: string | null
  sessionError: string | null
  sessionReadError: string | null
  sessionNoticeDismissed: boolean
  savedWorkspaceTabCount: number | null
  savedWorkspaceTabSequence: number
}

let persistChain: Promise<unknown> = Promise.resolve()
const settingsLoads = new WeakMap<object, Promise<boolean>>()
let systemThemeQuery: MediaQueryList | null = null

function defaultSettings(): AppSettings {
  return {
    general: { restoreSessionOnLaunch: false },
    appearance: { density: 'comfortable', theme: 'system' },
    reviewOrder: defaultReviewOrderRules(),
    dependencyInsights: defaultDependencyInsightSettings(),
    branchIntegration: { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: true },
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

export const useSettingsStore = defineStore('settings', {
  state: (): SettingsStoreState => ({
    settings: defaultSettings(),
    store: null,
    application: null,
    loaded: false,
    loading: false,
    saving: false,
    persistGeneration: FIRST_PERSIST_GENERATION,
    error: null,
    identityError: null,
    sessionError: null,
    sessionReadError: null,
    sessionNoticeDismissed: false,
    savedWorkspaceTabCount: null,
    savedWorkspaceTabSequence: FIRST_SESSION_COUNT_SEQUENCE,
  }),
  getters: {
    density(state): SurfaceDensity {
      return state.settings.appearance.density
    },
    theme(state): AppearanceTheme {
      return state.settings.appearance.theme
    },
    restoreSessionOnLaunch(state): boolean {
      return state.settings.general.restoreSessionOnLaunch
    },
    busy(state): boolean {
      return state.loading || state.saving
    },
  },
  actions: {
    initializeAppearance(): void {
      applyDensity(this.density)
      applyTheme(this.theme)
    },
    load(): Promise<boolean> {
      const inFlight = settingsLoads.get(this)
      if (inFlight !== undefined) return inFlight
      this.loading = true
      const request = Promise.resolve().then(async () => {
        const toasts = useToastStore()
        try {
          const result = await commands.getAppSettings()
          if (result.status === 'error') {
            this.error = SETTINGS_COPY.loadFailed
            toasts.show({ key: SETTINGS_TOAST_KEYS.load, kind: 'error', message: SETTINGS_COPY.loadFailed })
            return false
          }
          this.settings = result.data
          this.loaded = true
          this.error = null
          toasts.remove(SETTINGS_TOAST_KEYS.load)
          applyDensity(this.density)
          applyTheme(this.theme)
          return true
        } catch {
          this.error = SETTINGS_COPY.loadFailed
          toasts.show({ key: SETTINGS_TOAST_KEYS.load, kind: 'error', message: SETTINGS_COPY.loadFailed })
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
      this.identityError = null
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
      if (identityErrors.length > 0) this.identityError = identityErrors.join(' ')
      if (this.identityError === null) toasts.remove(SETTINGS_TOAST_KEYS.identityRead)
      else toasts.show({ key: SETTINGS_TOAST_KEYS.identityRead, kind: 'error', message: this.identityError })
      await this.loadSavedSession()
    },
    async loadSavedSession(): Promise<void> {
      const sessionSequence = ++this.savedWorkspaceTabSequence
      try {
        const session = await commands.getWorkspaceSession()
        if (sessionSequence !== this.savedWorkspaceTabSequence) return
        if (session.status === 'error') {
          this.savedWorkspaceTabCount = null
          this.reportSessionReadError()
        } else {
          this.savedWorkspaceTabCount = session.data?.tabs.length ?? 0
          this.clearSessionReadError()
        }
      } catch {
        if (sessionSequence === this.savedWorkspaceTabSequence) {
          this.savedWorkspaceTabCount = null
          this.reportSessionReadError()
        }
      }
    },
    async writeSettings(next: AppSettings): Promise<boolean> {
      const previous = this.settings
      const generation = ++this.persistGeneration
      this.settings = next
      applyDensity(next.appearance.density)
      applyTheme(next.appearance.theme)
      this.saving = true
      const toasts = useToastStore()
      try {
        const result = await commands.saveAppSettings(next)
        if (result.status === 'error') {
          this.rollback(generation, previous, SETTINGS_COPY.saveFailed)
          toasts.show({ key: SETTINGS_TOAST_KEYS.save, kind: 'error', message: SETTINGS_COPY.saveFailed })
          return false
        }
        this.error = null
        toasts.remove(SETTINGS_TOAST_KEYS.save)
        return true
      } catch {
        this.rollback(generation, previous, SETTINGS_COPY.saveFailed)
        toasts.show({ key: SETTINGS_TOAST_KEYS.save, kind: 'error', message: SETTINGS_COPY.saveFailed })
        return false
      } finally {
        this.saving = false
      }
    },
    rollback(generation: number, previous: AppSettings, message: string): void {
      this.error = message
      if (generation !== this.persistGeneration) return
      this.settings = previous
      applyDensity(previous.appearance.density)
      applyTheme(previous.appearance.theme)
    },
    persist(mutate: (current: AppSettings) => AppSettings): Promise<boolean> {
      const queued = persistChain.then(() => this.writeSettings(mutate(this.settings)))
      persistChain = queued.then(
        () => undefined,
        () => undefined,
      )
      return queued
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
    setRestoreSessionOnLaunch(restoreSessionOnLaunch: boolean): Promise<boolean> {
      return this.persist((current) => ({ ...current, general: { ...current.general, restoreSessionOnLaunch } }))
    },
    setSavedWorkspaceTabCount(count: number): void {
      this.savedWorkspaceTabSequence += 1
      this.savedWorkspaceTabCount = count
      this.clearSessionError()
      this.clearSessionReadError()
    },
    setBranchIntegrationDefault(defaultOperation: BranchIntegrationDefault): Promise<boolean> {
      return this.persist(current => ({ ...current, branchIntegration: { ...current.branchIntegration, defaultOperation } }))
    },
    setBranchIntegrationChoiceMenu(showChoiceMenu: boolean): Promise<boolean> {
      return this.persist(current => ({ ...current, branchIntegration: { ...current.branchIntegration, showChoiceMenu } }))
    },
    reportSessionError(): void {
      this.sessionError = SETTINGS_COPY.sessionPersistenceFailed
      this.sessionNoticeDismissed = false
      useToastStore().show({
        key: SETTINGS_TOAST_KEYS.session,
        kind: 'error',
        message: SETTINGS_COPY.sessionPersistenceFailed,
        action: {
          label: SETTINGS_COPY.retrySession,
          run: async () => {
            const persistence = await import('@/composables/useSessionPersistence')
            await persistence.retrySessionPersistence()
          },
        },
      })
    },
    clearSessionError(): void {
      this.sessionError = null
      this.sessionNoticeDismissed = false
      useToastStore().remove(SETTINGS_TOAST_KEYS.session)
    },
    dismissSessionNotice(): void {
      this.sessionNoticeDismissed = true
    },
    reportSessionReadError(): void {
      this.sessionReadError = SETTINGS_COPY.sessionReadFailed
      useToastStore().show({
        key: SETTINGS_TOAST_KEYS.sessionRead,
        kind: 'error',
        message: SETTINGS_COPY.sessionReadFailed,
        action: {
          label: SETTINGS_COPY.retrySessionRead,
          run: async () => { await this.loadSavedSession() },
        },
      })
    },
    clearSessionReadError(): void {
      this.sessionReadError = null
      useToastStore().remove(SETTINGS_TOAST_KEYS.sessionRead)
    },
    dismissError(): void {
      this.error = null
      useToastStore().remove(SETTINGS_TOAST_KEYS.load)
      useToastStore().remove(SETTINGS_TOAST_KEYS.save)
    },
  },
})
