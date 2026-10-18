import { defineStore } from 'pinia'

import { commands } from '@/api/ipcCommands'
import { INSIGHTS_COPY, INSIGHTS_MESSAGE_IDENTITY } from '@/constants/repositoryInsights'
import { REMOTE_SESSION_ERROR_CODES, REPOSITORY_GONE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useMessagesStore } from '@/stores/messages'
import { isJobSuperseded } from '@/utils/ipcError'
import type { ActivityQuery, IpcError, RepositoryActivity } from '@/types/generated/bindings'

interface IndexRead {
  snapshot: string | null
  error: IpcError | null
}

interface ActivityRead {
  data: RepositoryActivity | null
  error: IpcError | null
}

export const useRepositoryInsightsStore = defineStore('repositoryInsights', {
  actions: {
    reportReadFailure(path: string, error: IpcError, current: () => boolean): void {
      if (!current() || isJobSuperseded(error) || REPOSITORY_GONE_ERROR_CODES.has(error.code)
        || REMOTE_SESSION_ERROR_CODES.has(error.code)) return
      useMessagesStore().add({ key: JSON.stringify([INSIGHTS_MESSAGE_IDENTITY, path, error.code]),
        severity: 'error', source: INSIGHTS_COPY.heading, text: `${error.code}: ${error.message}` })
    },
    async readIndex(path: string, current: () => boolean): Promise<IndexRead> {
      try {
        const result = await commands.getCommitIndexStatus(path, null, false)
        if (result.status === 'ok') {
          const snapshot = result.data?.snapshot
          if (typeof snapshot !== 'string' || snapshot.length === 0) throw new Error(INSIGHTS_COPY.failed)
          return { snapshot, error: null }
        }
        if (isJobSuperseded(result.error)) return { snapshot: null, error: null }
        this.reportReadFailure(path, result.error, current)
        return { snapshot: null, error: result.error }
      } catch (reason) {
        if (isJobSuperseded(reason)) return { snapshot: null, error: null }
        const error: IpcError = { code: 'ipc', message: INSIGHTS_COPY.failed }
        this.reportReadFailure(path, error, current)
        return { snapshot: null, error }
      }
    },
    async readActivity(path: string, token: string, query: ActivityQuery, current: () => boolean): Promise<ActivityRead> {
      try {
        const result = await commands.getRepositoryActivity(path, token, query)
        if (result.status === 'ok') {
          if (result.data === null || result.data === undefined) throw new Error(INSIGHTS_COPY.failed)
          return { data: result.data, error: null }
        }
        if (isJobSuperseded(result.error)) return { data: null, error: null }
        this.reportReadFailure(path, result.error, current)
        return { data: null, error: result.error }
      } catch (reason) {
        if (isJobSuperseded(reason)) return { data: null, error: null }
        const error: IpcError = { code: 'ipc', message: INSIGHTS_COPY.failed }
        this.reportReadFailure(path, error, current)
        return { data: null, error }
      }
    },
  },
})
