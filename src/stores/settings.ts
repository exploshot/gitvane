import { defineStore } from 'pinia'

import { errorMessage } from '@/utils/ipcError'
import { defaultDependencyInsightSettings } from '@/constants/dependencyInsights'
import { defaultReviewOrderRules } from '@/constants/reviewOrder'
import { DENSITY_DOCUMENT_ATTRIBUTE, FIRST_PERSIST_GENERATION, SETTINGS_COPY } from '@/constants/settings'
import type { AppSettings, ApplicationIdentity, BranchIntegrationDefault, StoreIdentity, SurfaceDensity } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'

interface SettingsStoreState {
  settings: AppSettings
  store: StoreIdentity | null
  application: ApplicationIdentity | null
  savedWorkspaceTabCount: number | null
  loaded: boolean
  loading: boolean
  saving: boolean
  persistGeneration: number
  error: string | null
  identityError: string | null
  sessionReadError: string | null
  sessionError: string | null
}

let persistChain: Promise<unknown> = Promise.resolve()

function defaultSettings(): AppSettings {
  return {
    general: { restoreSessionOnLaunch: false },
    appearance: { density: 'comfortable' },
    reviewOrder: defaultReviewOrderRules(),
    dependencyInsights: defaultDependencyInsightSettings(),
    branchIntegration: { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: true },
  }
}

function applyDensity(density: SurfaceDensity): void {
  if (typeof document === 'undefined') return
  document.documentElement.dataset[DENSITY_DOCUMENT_ATTRIBUTE] = density
}

export const useSettingsStore = defineStore('settings', {
  state: (): SettingsStoreState => ({
    settings: defaultSettings(),
    store: null,
    application: null,
    savedWorkspaceTabCount: null,
    loaded: false,
    loading: false,
    saving: false,
    persistGeneration: FIRST_PERSIST_GENERATION,
    error: null,
    identityError: null,
    sessionReadError: null,
    sessionError: null,
  }),
  getters: {
    density(state): SurfaceDensity {
      return state.settings.appearance.density
    },
    restoreSessionOnLaunch(state): boolean {
      return state.settings.general.restoreSessionOnLaunch
    },
    busy(state): boolean {
      return state.loading || state.saving
    },
  },
  actions: {
    async load(): Promise<boolean> {
      if (this.loading) return this.loaded
      this.loading = true
      try {
        const result = await commands.getAppSettings()
        if (result.status === 'error') {
          this.error = `${SETTINGS_COPY.loadFailed} ${result.error.message}`
          return false
        }
        this.settings = result.data
        this.loaded = true
        this.error = null
        applyDensity(this.density)
        return true
      } catch (reason: unknown) {
        this.error = `${SETTINGS_COPY.loadFailed} ${errorMessage(reason, String(reason))}`
        return false
      } finally {
        this.loading = false
      }
    },
    async loadIdentities(): Promise<void> {
      this.identityError = null
      this.sessionReadError = null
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
      try {
        const session = await commands.getWorkspaceSession()
        if (session.status === 'error') {
          this.savedWorkspaceTabCount = null
          this.sessionReadError = SETTINGS_COPY.sessionLoadFailed
        } else {
          this.savedWorkspaceTabCount = session.data?.tabs.length ?? 0
        }
      } catch {
        this.savedWorkspaceTabCount = null
        this.sessionReadError = SETTINGS_COPY.sessionLoadFailed
      }
    },
    async writeSettings(next: AppSettings): Promise<boolean> {
      const previous = this.settings
      const generation = ++this.persistGeneration
      this.settings = next
      applyDensity(next.appearance.density)
      this.saving = true
      try {
        const result = await commands.saveAppSettings(next)
        if (result.status === 'error') {
          this.rollback(generation, previous, `${SETTINGS_COPY.saveFailed} ${result.error.message}`)
          return false
        }
        this.error = null
        return true
      } catch (reason: unknown) {
        this.rollback(generation, previous, `${SETTINGS_COPY.saveFailed} ${errorMessage(reason, String(reason))}`)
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
    setRestoreSessionOnLaunch(restoreSessionOnLaunch: boolean): Promise<boolean> {
      return this.persist((current) => ({ ...current, general: { ...current.general, restoreSessionOnLaunch } }))
    },
    setBranchIntegrationDefault(defaultOperation: BranchIntegrationDefault): Promise<boolean> {
      return this.persist(current => ({ ...current, branchIntegration: { ...current.branchIntegration, defaultOperation } }))
    },
    setBranchIntegrationChoiceMenu(showChoiceMenu: boolean): Promise<boolean> {
      return this.persist(current => ({ ...current, branchIntegration: { ...current.branchIntegration, showChoiceMenu } }))
    },
    reportSessionError(message: string): void {
      this.sessionError = message
    },
    clearSessionError(): void {
      this.sessionError = null
    },
    dismissError(): void {
      this.error = null
    },
  },
})
