import { defineStore } from 'pinia'

import { commands } from '@/api/ipcCommands'
import { FULL_OID_PATTERN } from '@/constants/oid'
import { INSIGHTS_COPY, INSIGHTS_HOURS, INSIGHTS_MESSAGE_IDENTITY, INSIGHTS_WEEKDAYS } from '@/constants/repositoryInsights'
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function isInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value)
}

function isCount(value: unknown): value is number {
  return isInteger(value) && value >= 0
}

function isActivityDay(value: unknown): boolean {
  return isRecord(value) && isInteger(value.day) && isCount(value.commits)
    && isCount(value.additions) && isCount(value.deletions)
}

function isActivityPunch(value: unknown): boolean {
  return isRecord(value) && isCount(value.weekday) && value.weekday < INSIGHTS_WEEKDAYS.length
    && isCount(value.hour) && value.hour < INSIGHTS_HOURS && isCount(value.commits)
}

function isActivityVolume(value: unknown): boolean {
  return isRecord(value) && isInteger(value.startDay) && isCount(value.commits)
    && isCount(value.additions) && isCount(value.deletions)
}

function isActivityCommit(value: unknown): boolean {
  return isRecord(value) && typeof value.sha === 'string' && FULL_OID_PATTERN.test(value.sha)
    && typeof value.summary === 'string' && typeof value.author === 'string'
    && isInteger(value.timestamp) && isCount(value.additions) && isCount(value.deletions)
}

function isActivityMatches(value: unknown): boolean {
  return isRecord(value) && Array.isArray(value.commits) && value.commits.every(isActivityCommit)
    && typeof value.hasMore === 'boolean'
}

function isRepositoryActivity(value: unknown): value is RepositoryActivity {
  if (!isRecord(value)) return false
  if (value.state === 'building') return true
  if (value.state === 'unavailable') {
    return value.reason === 'repository' || value.reason === 'remoteSession'
      || value.reason === 'historyIndex' || value.reason === 'cache'
  }
  return value.state === 'ready' && typeof value.snapshot === 'string' && value.snapshot.length > 0
    && isCount(value.indexedCount) && typeof value.isComplete === 'boolean'
    && typeof value.countsComplete === 'boolean' && isCount(value.lineIndexedCount)
    && typeof value.linesComplete === 'boolean'
    && Array.isArray(value.calendar) && value.calendar.every(isActivityDay)
    && Array.isArray(value.punchCard) && value.punchCard.every(isActivityPunch)
    && Array.isArray(value.volume) && value.volume.every(isActivityVolume)
    && Array.isArray(value.largest) && value.largest.every(isActivityCommit)
    && (value.matches === null || isActivityMatches(value.matches))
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
          if (!isRepositoryActivity(result.data)) throw new Error(INSIGHTS_COPY.failed)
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
