import { defineStore } from 'pinia'

import { commands } from '@/api/ipcCommands'
import { CHERRY_PICK_COPY } from '@/constants/cherryPick'
import type { CherryPickAction } from '@/constants/cherryPick'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useConflictStore } from '@/stores/conflict'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { isLiveTabOwner } from '@/stores/tabScope'
import { errorMessage } from '@/utils/ipcError'

interface CherryPickSession {
  inProgress: boolean
  ready: boolean
  pending: boolean
  generation: number
}

function failureKey(path: string): string {
  return JSON.stringify(['cherry-pick-recovery', path])
}

export const useCherryPickStore = defineStore('cherryPick', {
  state: () => ({ sessions: {} as Record<string, CherryPickSession> }),
  actions: {
    sessionFor(path: string): CherryPickSession {
      let session = this.sessions[path]
      if (session === undefined) {
        session = { inProgress: false, ready: false, pending: false, generation: 0 }
        this.sessions[path] = session
      }
      return this.sessions[path]
    },
    async recover(path: string): Promise<void> {
      const session = this.sessionFor(path)
      if (session.pending) return
      const generation = ++session.generation
      session.ready = false
      try {
        const result = await commands.cherryPickInProgress(path)
        if (generation !== session.generation) return
        if (result.status === 'error') {
          useMessagesStore().add({ key: failureKey(path), severity: 'error',
            source: CHERRY_PICK_COPY.recoveryFailed, text: result.error.message })
          return
        }
        if (typeof result.data !== 'boolean') {
          useMessagesStore().add({ key: failureKey(path), severity: 'error',
            source: CHERRY_PICK_COPY.recoveryFailed, text: CHERRY_PICK_COPY.invalidRecovery })
          return
        }
        session.inProgress = result.data
        session.ready = true
        useMessagesStore().dismissKey(failureKey(path))
      } catch (reason: unknown) {
        if (generation !== session.generation) return
        useMessagesStore().add({ key: failureKey(path), severity: 'error',
          source: CHERRY_PICK_COPY.recoveryFailed, text: errorMessage(reason, CHERRY_PICK_COPY.recoveryFailed) })
      }
    },
    async run(path: string, action: CherryPickAction, revisions: string[] = []): Promise<boolean> {
      const repository = useRepositoryStore()
      const session = this.sessionFor(path)
      if (session.pending || repository.repoPath !== path) return false
      const owner = { tabId: repository.activeTabId, path, loadGeneration: repository.loadGeneration }
      const tabEpoch = repository.activeTabEpoch
      const live = () => (owner.tabId !== null || repository.activeTabId === null)
        && isLiveTabOwner(owner, tabId => repository.resolveTab(tabId))
      const current = () => live() && repository.activeTabId === owner.tabId && repository.activeTabEpoch === tabEpoch
      session.pending = true
      session.generation += 1
      let succeeded = false
      try {
        const result = await useBackgroundTasksStore().track({ kind: 'component-progress', repoPath: path,
          subject: CHERRY_PICK_COPY.actions[action], identityKey: JSON.stringify(['cherry-pick', path]) },
        () => {
          switch (action) {
            case 'pick': return commands.cherryPickCommits(path, revisions)
            case 'continue': return commands.continueCherryPick(path)
            case 'abort': return commands.abortCherryPick(path)
            case 'skip': return commands.skipCherryPick(path)
          }
        }, { outcome: outcome => outcome.status === 'error'
          ? { kind: 'failed', message: outcome.error.message, code: outcome.error.code } : { kind: 'settled' } })
        succeeded = result.status === 'ok'
      } catch {
        succeeded = false
      } finally {
        try {
          if (live() && !await repository.refreshRepository(owner.tabId)) {
            useMessagesStore().add({ key: JSON.stringify(['cherry-pick-refresh', path]), severity: 'error',
              source: CHERRY_PICK_COPY.failed, text: CHERRY_PICK_COPY.refreshFailed })
          }
        } catch (reason: unknown) {
          useMessagesStore().add({ key: JSON.stringify(['cherry-pick-refresh', path]), severity: 'error',
            source: CHERRY_PICK_COPY.refreshFailed, text: errorMessage(reason, CHERRY_PICK_COPY.refreshFailed) })
        } finally {
          session.pending = false
          await this.recover(path)
          if (live() && session.inProgress) await useConflictStore().loadConflicts(path, owner.tabId)
          if (current() && session.inProgress) useShellStore().navigate({ view: 'repository', surface: 'conflicts' })
        }
      }
      return succeeded
    },
  },
})
