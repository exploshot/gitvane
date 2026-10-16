import { defineStore } from 'pinia'
import { toRaw } from 'vue'

import { isJobSuperseded, toIpcError } from '@/utils/ipcError'
import { SHELL_COPY } from '@/constants/copy'
import { STASH_COPY, STASH_LIST_JOB_PREFIX } from '@/constants/stash'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { TabId } from '@/stores/workspace'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { IpcError, JobId, StashEntry, StashListing } from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'

export type StashLoadState = 'idle' | 'loading' | 'ready' | 'error'

const stashJobQueryKey = `${STASH_LIST_JOB_PREFIX}${crypto.randomUUID()}`
function nextStashJob(): Promise<JobId> {
  return issueJobId(stashJobQueryKey)
}

interface StashRepoState {
  loadState: StashLoadState
  entries: StashEntry[]
  loadError: IpcError | null
  mutationError: IpcError | null
  pendingIndices: ReadonlySet<number>
  savePending: boolean
}

function initialRepoState(): StashRepoState {
  return { loadState: 'idle', entries: [], loadError: null, mutationError: null, pendingIndices: new Set(), savePending: false }
}

// see NGG-307, NGG-296
function isEntryMovedRefusal(error: IpcError): boolean {
  return error.refusal?.kind === 'stash' && error.refusal.reason === 'entryMoved'
}

function stashFailureKey(repoPath: string, operation: string, subject: string | null = null): string {
  return JSON.stringify(['stash', repoPath, operation, subject])
}

function publishStashFailure(repoPath: string, operation: string, error: IpcError, subject: string | null = null): void {
  useMessagesStore().add({ key: stashFailureKey(repoPath, operation, subject),
    failure: { kind: 'stash', code: error.code, repository: repoPath },
    severity: 'error', source: STASH_COPY.heading, text: error.message, detail: error.code })
}

interface StashStoreState {
  repos: Record<string, StashRepoState>
  generations: Record<string, number>
}

export const useStashStore = defineStore('stash', {
  state: (): StashStoreState => ({ repos: {}, generations: {} }),
  getters: {
    stateFor(state) {
      return (repoPath: string | null): StashRepoState => (repoPath === null ? initialRepoState() : state.repos[repoPath] ?? initialRepoState())
    },
    isPendingFor(state) {
      return (repoPath: string | null, index: number): boolean =>
        repoPath !== null && (state.repos[repoPath]?.pendingIndices.has(index) ?? false)
    },
  },
  actions: {
    repoState(repoPath: string): StashRepoState {
      const existing = this.repos[repoPath]
      if (existing !== undefined) return existing
      this.repos[repoPath] = initialRepoState()
      const inserted = this.repos[repoPath]
      if (inserted === undefined) throw new Error(STASH_COPY.repoStateInsertMissing)
      return inserted
    },
    setPending(repoPath: string, index: number, pending: boolean): void {
      const state = this.repoState(repoPath)
      const next = new Set(state.pendingIndices)
      if (pending) next.add(index)
      else next.delete(index)
      state.pendingIndices = next
    },
    async load(repoPath: string): Promise<void> {
      const state = this.repoState(repoPath)
      const generation = (this.generations[repoPath] ?? 0) + 1
      this.generations[repoPath] = generation
      state.loadState = 'loading'
      state.loadError = null
      try {
        const job = await nextStashJob()
        const result = await commandsForOwner(this).listStashes(repoPath, job)
        if (this.generations[repoPath] !== generation || toRaw(this.repos[repoPath]) !== toRaw(state)) return
        if (isSuperseded(result)) { state.loadState = 'idle'; return }
        if (result.status === 'error') {
          if (isJobSuperseded(result.error)) { state.loadState = 'idle'; return }
          state.loadError = result.error
          state.loadState = 'error'
          publishStashFailure(repoPath, 'load', result.error)
          return
        }
        state.entries = result.data.entries
        state.loadState = 'ready'
        useMessagesStore().dismissKey(stashFailureKey(repoPath, 'load'))
      } catch (reason: unknown) {
        if (this.generations[repoPath] !== generation || toRaw(this.repos[repoPath]) !== toRaw(state)) return
        if (isJobSuperseded(reason)) { state.loadState = 'idle'; return }
        state.loadError = toIpcError(reason, SHELL_COPY.ipcFailed)
        state.loadState = 'error'
        publishStashFailure(repoPath, 'load', state.loadError)
      }
    },
    reset(repoPath: string): void {
      this.generations[repoPath] = (this.generations[repoPath] ?? 0) + 1
      this.repos[repoPath] = initialRepoState()
    },
    evict(repoPath: string): void {
      delete this.repos[repoPath]
      delete this.generations[repoPath]
    },
    applyListing(repoPath: string, listing: StashListing): void {
      const state = this.repoState(repoPath)
      state.entries = listing.entries
      state.loadState = 'ready'
    },
    async afterMutation(): Promise<void> {
      await useRepositoryStore().refreshRepository()
    },
    async save(repoPath: string, message: string, includeUntracked: boolean): Promise<boolean> {
      const state = this.repoState(repoPath)
      state.savePending = true
      state.mutationError = null
      try {
        const result = await commands.saveStash(repoPath, { message: message.length === 0 ? null : message, includeUntracked, keepIndex: false })
        if (toRaw(this.repos[repoPath]) !== toRaw(state)) return false
        if (result.status === 'error') {
          state.mutationError = result.error
          publishStashFailure(repoPath, 'save', result.error)
          return false
        }
        await this.load(repoPath)
        await this.afterMutation()
        useMessagesStore().dismissKey(stashFailureKey(repoPath, 'save'))
        return true
      } catch (reason: unknown) {
        if (toRaw(this.repos[repoPath]) !== toRaw(state)) return false
        state.mutationError = toIpcError(reason, SHELL_COPY.ipcFailed)
        publishStashFailure(repoPath, 'save', state.mutationError)
        return false
      } finally {
        state.savePending = false
      }
    },
    async handleMutationRefusal(repoPath: string, error: IpcError): Promise<IpcError> {
      if (!isEntryMovedRefusal(error)) return error
      await this.load(repoPath)
      return { ...error, message: STASH_COPY.entryMoved }
    },
    async refreshRefusedMutation(repoPath: string, state: StashRepoState, tabId: TabId | null, loadGeneration: number | undefined, error: IpcError): Promise<void> {
      if (isEntryMovedRefusal(error)) return
      const repository = useRepositoryStore()
      const current = () => {
        if (toRaw(this.repos[repoPath]) !== toRaw(state) || (tabId === null && repository.activeTabId !== null)) return null
        const tab = repository.resolveTab(tabId)
        return tab?.state.repoPath === repoPath && tab.handles.loadGeneration === loadGeneration ? tab : null
      }
      if (current() === null) return
      try {
        await repository.refreshRepository(tabId)
        if (current() !== null) useMessagesStore().dismissKey(stashFailureKey(repoPath, 'refresh'))
      } catch (reason: unknown) {
        const tab = current()
        if (tab !== null) {
          tab.state.refreshError = toIpcError(reason, SHELL_COPY.ipcFailed)
          tab.state.refreshState = 'error'
          publishStashFailure(repoPath, 'refresh', tab.state.refreshError)
        }
      }
    },
    async apply(repoPath: string, index: number, oid: string, reinstateIndex: boolean): Promise<boolean> {
      const state = this.repoState(repoPath)
      const repository = useRepositoryStore()
      const tabId = repository.activeTabId
      const loadGeneration = repository.resolveTab(tabId)?.handles.loadGeneration
      this.setPending(repoPath, index, true)
      state.mutationError = null
      try {
        const result = await commands.applyStash(repoPath, { index, oid, reinstateIndex })
        if (toRaw(this.repos[repoPath]) !== toRaw(state)) return false
        if (result.status === 'error') {
          state.mutationError = await this.handleMutationRefusal(repoPath, result.error)
          publishStashFailure(repoPath, 'apply', state.mutationError, oid)
          await this.refreshRefusedMutation(repoPath, state, tabId, loadGeneration, result.error)
          return false
        }
        this.applyListing(repoPath, result.data)
        await this.afterMutation()
        useMessagesStore().dismissKey(stashFailureKey(repoPath, 'apply', oid))
        return true
      } catch (reason: unknown) {
        if (toRaw(this.repos[repoPath]) === toRaw(state)) {
          const error = toIpcError(reason, SHELL_COPY.ipcFailed)
          state.mutationError = error
          publishStashFailure(repoPath, 'apply', error, oid)
          await this.refreshRefusedMutation(repoPath, state, tabId, loadGeneration, error)
        }
        return false
      } finally {
        if (toRaw(this.repos[repoPath]) === toRaw(state)) this.setPending(repoPath, index, false)
      }
    },
    async pop(repoPath: string, index: number, oid: string, reinstateIndex: boolean): Promise<boolean> {
      const state = this.repoState(repoPath)
      const repository = useRepositoryStore()
      const tabId = repository.activeTabId
      const loadGeneration = repository.resolveTab(tabId)?.handles.loadGeneration
      this.setPending(repoPath, index, true)
      state.mutationError = null
      try {
        const result = await commands.popStash(repoPath, { index, oid, reinstateIndex })
        if (toRaw(this.repos[repoPath]) !== toRaw(state)) return false
        if (result.status === 'error') {
          state.mutationError = await this.handleMutationRefusal(repoPath, result.error)
          publishStashFailure(repoPath, 'pop', state.mutationError, oid)
          await this.refreshRefusedMutation(repoPath, state, tabId, loadGeneration, result.error)
          return false
        }
        this.applyListing(repoPath, result.data)
        await this.afterMutation()
        useMessagesStore().dismissKey(stashFailureKey(repoPath, 'pop', oid))
        return true
      } catch (reason: unknown) {
        if (toRaw(this.repos[repoPath]) === toRaw(state)) {
          const error = toIpcError(reason, SHELL_COPY.ipcFailed)
          state.mutationError = error
          publishStashFailure(repoPath, 'pop', error, oid)
          await this.refreshRefusedMutation(repoPath, state, tabId, loadGeneration, error)
        }
        return false
      } finally {
        if (toRaw(this.repos[repoPath]) === toRaw(state)) this.setPending(repoPath, index, false)
      }
    },
    async drop(repoPath: string, index: number, oid: string): Promise<boolean> {
      const state = this.repoState(repoPath)
      this.setPending(repoPath, index, true)
      state.mutationError = null
      try {
        const result = await commands.dropStash(repoPath, { index, oid })
        if (toRaw(this.repos[repoPath]) !== toRaw(state)) return false
        if (result.status === 'error') {
          state.mutationError = await this.handleMutationRefusal(repoPath, result.error)
          publishStashFailure(repoPath, 'drop', state.mutationError, oid)
          return false
        }
        this.applyListing(repoPath, result.data)
        await this.afterMutation()
        useMessagesStore().dismissKey(stashFailureKey(repoPath, 'drop', oid))
        return true
      } catch (reason: unknown) {
        if (toRaw(this.repos[repoPath]) !== toRaw(state)) return false
        state.mutationError = toIpcError(reason, SHELL_COPY.ipcFailed)
        publishStashFailure(repoPath, 'drop', state.mutationError, oid)
        return false
      } finally {
        if (toRaw(this.repos[repoPath]) === toRaw(state)) this.setPending(repoPath, index, false)
      }
    },
  },
})
