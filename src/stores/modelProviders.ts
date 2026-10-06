import { defineStore } from 'pinia'
import { MODEL_PROVIDER_COPY, MODEL_PROVIDER_MIN_CONCURRENCY } from '@/constants/settings'
import { commands } from '@/types/generated/bindings'
import type { AccountProfile, ModelProviderSnapshot } from '@/types/generated/bindings'

interface ModelProvidersState {
  snapshot: ModelProviderSnapshot | null
  loading: boolean
  pending: boolean
  error: string | null
}

export const useModelProvidersStore = defineStore('modelProviders', {
  state: (): ModelProvidersState => ({ snapshot: null, loading: false, pending: false, error: null }),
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
