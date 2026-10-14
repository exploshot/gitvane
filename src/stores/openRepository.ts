import { ref, toRef, watch } from 'vue'
import { defineStore } from 'pinia'

import { errorMessage } from '@/utils/ipcError'
import { REPOSITORY_COPY } from '@/constants/copy'
import { REPOSITORY_PATH_UNAVAILABLE_ERROR_CODE } from '@/constants/repositoryRefresh'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import type { OpenRepositoryPathResult } from '@/composables/useRepositoryNavigation'
import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/api/ipcCommands'

export const useOpenRepositoryStore = defineStore('openRepository', {
  actions: {
    createSession() {
      const { openPath } = useRepositoryNavigation()
      const shell = useShellStore()
      const workspace = useWorkspaceStore()
      const repository = useRepositoryStore()
      const messages = useMessagesStore()
      const opening = toRef(shell, 'repositoryPickerOpen')
      const openResult = ref<'idle' | 'pending' | 'opened' | 'cancelled' | 'failed'>('idle')

      function fail(message: string, subject: string): void {
        openResult.value = 'failed'
        messages.add({ key: `repository-open:${subject}`,
          identity: { kind: 'repository-open', subject }, severity: 'error',
          source: REPOSITORY_COPY.unavailableHeading, text: message })
      }

      async function waitForRepository(path: string): Promise<OpenRepositoryPathResult> {
        const repoPath = canonicalRepositoryPath(path)
        const tabId = workspace.repositoryTabFor(repoPath)?.id
        if (tabId === undefined) return { status: 'unavailable', error: null }
        const selectedTabId: string = tabId

        function settled(): OpenRepositoryPathResult | null {
          const tab = repository.resolveTab(selectedTabId)
          if (workspace.tabFor(selectedTabId)?.repoPath !== repoPath || tab === null || tab.state.repoPath !== repoPath) {
            return { status: 'unavailable', error: null }
          }
          if (tab.state.loadState === 'loading' || tab.state.branchCheckoutPending) return null
          if (tab.state.loadState === 'ready') return { status: 'opened' }
          return { status: 'unavailable', error: tab.state.error }
        }

        let pending = repository.pendingRepositoryLoad(selectedTabId)
        while (pending !== null) {
          let failed = false
          let loadResult: Awaited<typeof pending> | null = null
          try {
            loadResult = await pending
          } catch {
            failed = true
          }
          const next = repository.pendingRepositoryLoad(selectedTabId)
          if (next !== null && next !== pending) {
            pending = next
            continue
          }
          if (failed) {
            const tab = repository.resolveTab(selectedTabId)
            return { status: 'unavailable', error: tab?.state.repoPath === repoPath ? tab.state.error : null }
          }
          if (loadResult?.status === 'unavailable') return loadResult
          const result = settled()
          if (result !== null) return result
          break
        }

        return new Promise(resolve => {
          const stop = watch(settled, result => {
            if (result === null) return
            stop()
            resolve(result)
          })
          const result = settled()
          if (result !== null) {
            stop()
            resolve(result)
          }
        })
      }

      async function openRepository(expectedPath?: string): Promise<void> {
        if (opening.value) return
        opening.value = true
        openResult.value = 'pending'

        try {
          const result = await commands.openRepository()
          if (result.status === 'error') {
            fail(result.error.message, expectedPath ?? '')
            return
          }
          const endpoint = result.data
          if (endpoint === null) {
            openResult.value = 'cancelled'
            return
          }
          if (endpoint.kind !== 'local' || endpoint.path.length === 0) {
            fail(REPOSITORY_COPY.invalidSelection, expectedPath ?? '')
            return
          }
          if (expectedPath !== undefined) {
            const resolved = await commands.canonicalizeRepositoryPath(expectedPath)
            if (resolved.status === 'error') {
              fail(resolved.error.message, expectedPath)
              return
            }
            if (canonicalRepositoryPath(endpoint.path) !== canonicalRepositoryPath(resolved.data)) {
              fail(REPOSITORY_COPY.grantPathMismatch, expectedPath)
              return
            }
          }
          const path = expectedPath === undefined ? endpoint.path : expectedPath
          const grants = await commands.listRepositoryGrants()
          if (grants.status === 'error') {
            fail(grants.error.message, path)
            return
          }
          if (!Array.isArray(grants.data.grants)) {
            fail(WORKSPACE_COPY.invalidGrantResponse, path)
            return
          }
          const opened = await openPath(path, null, { reloadGranted: true, grantConfirmed: expectedPath !== undefined })
          const loaded = opened.status === 'pending' ? await waitForRepository(path) : opened
          if (loaded.status === 'unavailable') {
            if (loaded.error === null) {
              const repoPath = canonicalRepositoryPath(path)
              const tabId = workspace.repositoryTabFor(repoPath)?.id
              const tab = tabId === undefined ? null : repository.resolveTab(tabId)
              if (tab?.state.repoPath === repoPath && tab.state.loadState !== 'ready') {
                tab.state.error = { code: REPOSITORY_PATH_UNAVAILABLE_ERROR_CODE, message: REPOSITORY_COPY.unavailableDetail }
                tab.state.unavailableScope = 'repository'
                tab.state.loadState = 'error'
              }
              fail(REPOSITORY_COPY.unavailableDetail, path)
              return
            }
            openResult.value = 'failed'
            return
          }
          openResult.value = 'opened'
        } catch (reason: unknown) {
          fail(errorMessage(reason, REPOSITORY_COPY.pickerFailed), expectedPath ?? '')
        } finally {
          opening.value = false
        }
      }

      return { openRepository, opening, openResult }
    },
  },
})
