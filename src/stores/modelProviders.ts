import { defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { AGENT_RUN_LIFECYCLE_EVENT, MODEL_PROVIDER_COPY, MODEL_PROVIDER_LOGIN_POLL_INTERVAL_MS, MODEL_PROVIDER_MIN_CONCURRENCY, MODEL_PROVIDER_TOOL_LABELS } from '@/constants/settings'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { retryTransientRead, ipcErrorCode } from '@/utils/ipcError'
import type { AccountProfile, AccountToolKind, ModelProviderSnapshot } from '@/types/generated/bindings'

const MODEL_PROVIDER_EVENT_SCOPE = 'events'
const MODEL_PROVIDER_CLIPBOARD_SCOPE = 'clipboard'

interface ModelProvidersState {
  snapshot: ModelProviderSnapshot | null
  loading: boolean
  pending: boolean
  error: string | null
  loginAccountIds: string[]
  terminalFallbackIds: string[]
  connectingTool: AccountToolKind | null
  connectingAccountId: string | null
}

export const useModelProvidersStore = defineStore('modelProviders', {
  state: (): ModelProvidersState => ({ snapshot: null, loading: false, pending: false, error: null, loginAccountIds: [], terminalFallbackIds: [], connectingTool: null, connectingAccountId: null }),
  actions: {
    async subscribeRunEvents(refresh: () => void, isActive: () => boolean): Promise<(() => void) | null> {
      if (!isTauri()) return null
      try {
        return await listen<unknown>(AGENT_RUN_LIFECYCLE_EVENT, event => {
          if (typeof event.payload !== 'object' || event.payload === null) return
          const replay = (event.payload as Record<string, unknown>).replay
          if (typeof replay !== 'object' || replay === null) return
          const events = (replay as Record<string, unknown>).events
          if (Array.isArray(events) && events.length > 0 && isActive()) refresh()
        })
      } catch {
        if (isActive()) useBackgroundTasksStore().recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.load,
          identityKey: MODEL_PROVIDER_EVENT_SCOPE }, MODEL_PROVIDER_COPY.eventsUnavailable, null, true)
        return null
      }
    },
    async copyCommand(command: string): Promise<void> {
      try {
        await navigator.clipboard.writeText(command)
      } catch {
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.copyCommand,
          identityKey: MODEL_PROVIDER_CLIPBOARD_SCOPE }, MODEL_PROVIDER_COPY.copyFailed, null, true)
      }
    },
    async load(): Promise<boolean> {
      if (this.pending) return false
      const tasks = useBackgroundTasksStore()
      this.loading = true
      try {
        const result = await retryTransientRead(() => commands.getModelProviderSnapshot())
        if (result.status === 'error') {
          this.snapshot = null
          this.error = MODEL_PROVIDER_COPY.loadFailed
          this.loading = false
          tasks.recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.load },
            MODEL_PROVIDER_COPY.loadFailed, { available: () => !this.pending,
              run: () => { void this.load() } }, true, result.error.code)
          return false
        }
        this.snapshot = result.data
        this.error = null
        tasks.resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: MODEL_PROVIDER_COPY.load, identityKey: null })
        return true
      } catch (reason: unknown) {
        this.snapshot = null
        this.error = MODEL_PROVIDER_COPY.loadFailed
        this.loading = false
        tasks.recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.load },
          MODEL_PROVIDER_COPY.loadFailed, { available: () => !this.pending,
            run: () => { void this.load() } }, true, ipcErrorCode(reason))
        return false
      } finally {
        this.loading = false
      }
    },
    async mutate(command: (revision: string) => Promise<{ status: 'ok'; data: ModelProviderSnapshot } | { status: 'error'; error: { code: string } }>): Promise<boolean> {
      if (this.pending || this.loading || this.snapshot === null) return false
      this.pending = true
      this.error = null
      try {
        const result = await command(this.snapshot.revision)
        if (result.status === 'error') {
          this.error = result.error.code === 'account_registry' ? MODEL_PROVIDER_COPY.invalidChange : MODEL_PROVIDER_COPY.changeFailed
          useBackgroundTasksStore().recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.saveAccount },
            this.error, null, true, result.error.code)
          return false
        }
        this.snapshot = result.data
        return true
      } catch {
        this.error = MODEL_PROVIDER_COPY.changeFailed
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.saveAccount },
          MODEL_PROVIDER_COPY.changeFailed, null, true)
        return false
      } finally {
        this.pending = false
      }
    },
    async add(profile: AccountProfile): Promise<boolean> {
      return this.mutate(revision => commands.addModelProviderAccount(profile, revision))
    },
    async connect(tool: AccountToolKind): Promise<void> {
      this.connectingTool = tool
      await this.beginLogin(tool, null)
    },
    async cancelConnecting(): Promise<void> {
      const accountId = this.connectingAccountId
      const tool = this.connectingTool
      if (accountId !== null && tool !== null) await this.cancelLogin(accountId, MODEL_PROVIDER_COPY.signingIn(MODEL_PROVIDER_TOOL_LABELS[tool]))
    },
    async signIn(accountId: string, tool: AccountToolKind): Promise<void> {
      await this.beginLogin(tool, accountId)
    },
    async beginLogin(tool: AccountToolKind, accountId: string | null): Promise<void> {
      const tasks = useBackgroundTasksStore()
      const subject = MODEL_PROVIDER_COPY.signingIn(MODEL_PROVIDER_TOOL_LABELS[tool])
      let result
      try {
        result = await commands.beginModelProviderLogin(tool, accountId)
      } catch {
        tasks.recordFailure({ kind: 'component-progress', subject, identityKey: accountId ?? tool }, MODEL_PROVIDER_COPY.loginFailed, null, true, 'model_provider_login_failed')
        if (accountId === null) this.connectingTool = null
        return
      }
      if (result.status === 'error') {
        tasks.recordFailure({ kind: 'component-progress', subject, identityKey: accountId ?? tool }, MODEL_PROVIDER_COPY.loginFailed, null, true, result.error.code)
        if (accountId === null) this.connectingTool = null
        return
      }
      if (result.data.phase === 'unavailable') {
        if (this.snapshot !== null) {
          if (tool === 'claude_code') this.snapshot.claudeAvailable = false
          else this.snapshot.codexAvailable = false
        }
        if (accountId === null) this.connectingTool = null
        return
      }
      const id = result.data.accountId
      if (id === null) {
        if (accountId === null) this.connectingTool = null
        return
      }
      if (accountId === null) this.connectingAccountId = id
      this.loginAccountIds = [...this.loginAccountIds, id]
      const taskId = tasks.begin({ kind: 'component-progress', subject, identityKey: id,
        phase: 'running', cancel: () => { void this.cancelLogin(id, subject) } })
      await this.load()
      void this.trackLogin(id, taskId)
    },
    async cancelLogin(accountId: string, subject: string): Promise<void> {
      const tasks = useBackgroundTasksStore()
      try {
        const result = await commands.cancelModelProviderLogin(accountId)
        if (result.status === 'error') {
          tasks.recordFailure({ kind: 'component-progress', subject, identityKey: accountId }, MODEL_PROVIDER_COPY.loginFailed, null, true, result.error.code)
        }
      } catch {
        tasks.recordFailure({ kind: 'component-progress', subject, identityKey: accountId }, MODEL_PROVIDER_COPY.loginFailed, null, true, 'model_provider_login_failed')
      }
    },
    async trackLogin(accountId: string, taskId: number): Promise<void> {
      const tasks = useBackgroundTasksStore()
      for (;;) {
        await new Promise<void>(resolve => { setTimeout(resolve, MODEL_PROVIDER_LOGIN_POLL_INTERVAL_MS) })
        let result
        try {
          result = await commands.pollModelProviderLogin(accountId)
        } catch {
          tasks.fail(taskId, MODEL_PROVIDER_COPY.loginFailed, null, true, 'model_provider_login_failed')
          break
        }
        if (result.status === 'error') {
          tasks.fail(taskId, MODEL_PROVIDER_COPY.loginFailed, null, true, result.error.code)
          break
        }
        if (result.data.terminalFallback && !this.terminalFallbackIds.includes(accountId)) {
          this.terminalFallbackIds = [...this.terminalFallbackIds, accountId]
        }
        if (result.data.phase === 'running') continue
        if (result.data.phase === 'failed') {
          tasks.fail(taskId, MODEL_PROVIDER_COPY.loginFailed, null, true, result.data.code ?? 'model_provider_login_failed')
        } else if (result.data.phase === 'cancelled') tasks.abandon(taskId)
        else tasks.settle(taskId)
        break
      }
      this.loginAccountIds = this.loginAccountIds.filter(id => id !== accountId)
      this.terminalFallbackIds = this.terminalFallbackIds.filter(id => id !== accountId)
      if (this.connectingAccountId === accountId) {
        this.connectingAccountId = null
        this.connectingTool = null
      }
      await this.load()
    },
    async rename(accountId: string, label: string): Promise<boolean> {
      return this.mutate(revision => commands.renameModelProviderAccount(accountId, label, revision))
    },
    async remove(accountId: string): Promise<boolean> {
      return this.mutate(revision => commands.removeModelProviderAccount(accountId, revision))
    },
    async reorder(accountId: string, direction: -1 | 1): Promise<boolean> {
      const accounts = this.snapshot?.accounts
      if (accounts === undefined) return false
      const index = accounts.findIndex(account => account.id === accountId)
      if (index < 0) return false
      const adjacent = index + direction
      if (adjacent < 0 || adjacent >= accounts.length) return false
      const accountIds = accounts.map(account => account.id)
      const adjacentId = accountIds[adjacent]
      const selectedId = accountIds[index]
      if (adjacentId === undefined || selectedId === undefined) return false
      accountIds[index] = adjacentId
      accountIds[adjacent] = selectedId
      return this.mutate(revision => commands.reorderModelProviderAccounts(accountIds, revision))
    },
    async setEnabled(accountId: string, enabled: boolean): Promise<boolean> {
      return this.mutate(revision => commands.setModelProviderAccountEnabled(accountId, enabled, revision))
    },
    async setConcurrency(accountId: string, concurrencyCap: number): Promise<boolean> {
      if (!Number.isSafeInteger(concurrencyCap) || concurrencyCap < MODEL_PROVIDER_MIN_CONCURRENCY) {
        this.error = MODEL_PROVIDER_COPY.invalidConcurrency
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', subject: MODEL_PROVIDER_COPY.maxParallelRuns, identityKey: accountId }, MODEL_PROVIDER_COPY.invalidConcurrency, null, true)
        return false
      }
      return this.mutate(revision => commands.setModelProviderAccountConcurrency(accountId, concurrencyCap, revision))
    },
  },
})
