import { defineStore } from 'pinia'
import { MODEL_PROVIDER_COPY, MODEL_PROVIDER_LOGIN_POLL_INTERVAL_MS, MODEL_PROVIDER_MIN_CONCURRENCY, MODEL_PROVIDER_TOOL_LABELS } from '@/constants/settings'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { AccountProfile, AccountToolKind, ModelProviderSnapshot } from '@/types/generated/bindings'

interface ModelProvidersState {
  snapshot: ModelProviderSnapshot | null
  loading: boolean
  pending: boolean
  error: string | null
  loginAccountIds: string[]
  terminalFallbackIds: string[]
}

export const useModelProvidersStore = defineStore('modelProviders', {
  state: (): ModelProvidersState => ({ snapshot: null, loading: false, pending: false, error: null, loginAccountIds: [], terminalFallbackIds: [] }),
  actions: {
    async load(): Promise<boolean> {
      if (this.pending) return false
      this.loading = true
      try {
        const result = await commands.getModelProviderSnapshot()
        if (result.status === 'error') {
          this.snapshot = null
          this.error = MODEL_PROVIDER_COPY.loadFailed
          return false
        }
        this.snapshot = result.data
        this.error = null
        return true
      } catch {
        this.snapshot = null
        this.error = MODEL_PROVIDER_COPY.loadFailed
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
          return false
        }
        this.snapshot = result.data
        return true
      } catch {
        this.error = MODEL_PROVIDER_COPY.changeFailed
        return false
      } finally {
        this.pending = false
      }
    },
    async add(profile: AccountProfile): Promise<boolean> {
      return this.mutate(revision => commands.addModelProviderAccount(profile, revision))
    },
    async connect(tool: AccountToolKind): Promise<void> {
      await this.beginLogin(tool, null)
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
        return
      }
      if (result.status === 'error') {
        tasks.recordFailure({ kind: 'component-progress', subject, identityKey: accountId ?? tool }, MODEL_PROVIDER_COPY.loginFailed, null, true, result.error.code)
        return
      }
      if (result.data.phase === 'unavailable') {
        if (this.snapshot !== null) {
          if (tool === 'claude_code') this.snapshot.claudeAvailable = false
          else this.snapshot.codexAvailable = false
        }
        return
      }
      const id = result.data.accountId
      if (id === null) return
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
      const selected = accounts[index]
      if (selected === undefined) return false
      const lane = selected.lane
      const peers = accounts.map((account, position) => account.lane === lane ? position : -1).filter(position => position >= 0)
      const peerIndex = peers.indexOf(index)
      const adjacent = peers[peerIndex + direction]
      if (adjacent === undefined) return false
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
        return false
      }
      return this.mutate(revision => commands.setModelProviderAccountConcurrency(accountId, concurrencyCap, revision))
    },
  },
})
