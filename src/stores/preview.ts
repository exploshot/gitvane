import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'
import { getPreviewConfiguration, getPreviewSession, resolvePreviewIdentity, startPreview, stopPreview } from '@/api/preview'
import { IpcApiError } from '@/api/ipcResult'
import { PREVIEW_COPY } from '@/constants/preview'
import { REVIEW_REPOSITORY_NOT_IN_SESSION, REVIEW_REPOSITORY_PATH_UNAVAILABLE } from '@/constants/reviewRepository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { IpcError, PreviewIdentity, PreviewSession, PreviewSettings, PreviewUnavailable } from '@/types/generated/bindings'

const DEFINITIVE_START_REFUSALS = new Set<PreviewUnavailable>([
  'repository', 'pullRequest', 'configuration', 'authorization',
])
const MISSING_REPOSITORY_CODES = new Set<IpcError['code']>([
  'repository_not_found', REVIEW_REPOSITORY_PATH_UNAVAILABLE, REVIEW_REPOSITORY_NOT_IN_SESSION,
])

function repositoryFailure(reason: unknown): boolean {
  return reason instanceof IpcApiError && MISSING_REPOSITORY_CODES.has(reason.ipcError.code)
}

export interface PreviewState {
  key: string
  revision: string
  identity: PreviewIdentity | null
  settings: PreviewSettings | null
  session: PreviewSession | null
  staleRevision: string | null
  unavailable: PreviewUnavailable | null
  unavailableFromSessionLookup: boolean
  error: string | null
  startError: IpcError | null
  loading: boolean
  sessionLookups: number
  sessionLookupGeneration: number
  startBaselineGeneration: number | null
  startPendingConfirmation: boolean
  stopPendingConfirmation: boolean
  starting: boolean
  stopping: boolean
  cancelRequested: boolean
  queuedOpen: { repositoryPath: string | null; pullRequestId: string | null; revision: string; force: boolean } | null
}

function identityMatches(left: PreviewIdentity, right: PreviewIdentity): boolean {
  return left.repositoryIdentity === right.repositoryIdentity
    && left.providerRepositoryId === right.providerRepositoryId
    && left.pullRequestId === right.pullRequestId
    && left.revision === right.revision
}

export const usePreviewStore = defineStore('preview', () => {
  const records = ref<Record<string, PreviewState>>({})

  function current(tabId: string, state: PreviewState): boolean {
    return records.value[tabId] === state
  }

  async function open(tabId: string, repositoryPath: string | null, pullRequestId: string | null, revision: string, force = false): Promise<void> {
    const key = JSON.stringify([repositoryPath, pullRequestId, revision])
    const prior = records.value[tabId]
    if (prior?.key === key && !force) return
    if (prior?.starting) {
      prior.queuedOpen = { repositoryPath, pullRequestId, revision, force }
      await stop(tabId)
      return
    }
    if (prior?.stopping) return
    if (prior?.startPendingConfirmation || prior?.unavailableFromSessionLookup
      || (prior?.session !== null && prior?.session !== undefined
        && (prior.stopPendingConfirmation || prior.session.guestRunning !== false))) {
      if (!await stop(tabId)) return
    }
    if (records.value[tabId] !== prior) return
    const state = reactive<PreviewState>({
      key, revision, identity: null, settings: null, session: null,
      staleRevision: force ? null : prior?.session?.identity.revision ?? prior?.staleRevision ?? null,
      unavailable: null, unavailableFromSessionLookup: false, error: null, startError: null, loading: false,
      sessionLookups: 0, sessionLookupGeneration: 0, startBaselineGeneration: null,
      startPendingConfirmation: false, stopPendingConfirmation: false,
      starting: false, stopping: false, cancelRequested: false, queuedOpen: null,
    })
    records.value[tabId] = state
    if (repositoryPath === null) { state.unavailable = 'repository'; return }
    if (pullRequestId === null) { state.unavailable = 'pullRequest'; return }
    state.loading = true
    const tasks = useBackgroundTasksStore()
    const taskId = tasks.begin({ kind: 'preview', repoPath: repositoryPath, identityKey: key, detail: PREVIEW_COPY.loading })
    try {
      const resolved = await resolvePreviewIdentity(repositoryPath, pullRequestId, revision)
      if (!current(tabId, state)) return
      if (resolved.kind === 'unavailable') { state.unavailable = resolved.value; return }
      state.identity = resolved.value
      const configuration = await getPreviewConfiguration(resolved.value)
      if (!current(tabId, state)) return
      if (configuration.kind === 'unavailable') { state.unavailable = configuration.value; return }
      if (!identityMatches(configuration.value.identity, resolved.value)) {
        state.unavailable = 'configuration'
        return
      }
      state.settings = configuration.value
      await refresh(tabId)
    } catch (reason: unknown) {
      if (current(tabId, state)) {
        if (repositoryFailure(reason)) state.unavailable = 'repository'
        else state.error = PREVIEW_COPY.error
      }
    } finally {
      if (current(tabId, state)) {
        state.loading = false
        if (state.error === null) tasks.settle(taskId)
        else tasks.fail(taskId, state.error, null)
      } else tasks.abandon(taskId)
    }
  }

  async function refresh(tabId: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null) return
    const observed = state.session
    const generation = state.session?.generation ?? null
    state.sessionLookups += 1
    const lookupGeneration = ++state.sessionLookupGeneration
    try {
      const outcome = await getPreviewSession(identity)
      if (!current(tabId, state) || state.identity !== identity || state.session !== observed
        || state.sessionLookupGeneration !== lookupGeneration) return
      if (state.starting) return
      if (state.unavailable !== null && !state.unavailableFromSessionLookup
        && !state.startPendingConfirmation) return
      if (outcome.kind === 'session' && (!identityMatches(outcome.value.identity, identity)
        || (generation !== null && outcome.value.generation < generation))) return
      if (outcome.kind === 'session' && state.startPendingConfirmation
        && state.startBaselineGeneration !== null
        && outcome.value.generation <= state.startBaselineGeneration) return
      if (outcome.kind === 'session') {
        state.session = outcome.value
        if (state.startError !== null && (observed === null || outcome.value.generation > observed.generation)) {
          state.error = null
          state.startError = null
        }
        state.startPendingConfirmation = false
        state.startBaselineGeneration = null
        if (outcome.value.phase === 'stopped' && outcome.value.guestRunning === false) {
          state.stopPendingConfirmation = false
        }
        state.unavailable = null
        state.unavailableFromSessionLookup = false
      } else if (outcome.kind === 'absent') {
        if (!state.stopPendingConfirmation) {
          state.session = null
          state.startPendingConfirmation = false
          state.startBaselineGeneration = null
          if (state.unavailableFromSessionLookup) {
            state.unavailable = null
            state.unavailableFromSessionLookup = false
          }
        }
      } else {
        if (state.unavailable !== 'repository' && (state.unavailable === null || state.unavailableFromSessionLookup)) {
          state.unavailable = outcome.value
          state.unavailableFromSessionLookup = true
        }
      }
    } catch (reason: unknown) {
      if (current(tabId, state) && !state.starting && state.session === observed
        && state.sessionLookupGeneration === lookupGeneration) {
        if (repositoryFailure(reason)) {
          state.unavailable = 'repository'
          state.unavailableFromSessionLookup = true
        } else if (state.unavailable === null || state.unavailableFromSessionLookup && state.unavailable !== 'repository') {
          state.unavailable = 'session'
          state.unavailableFromSessionLookup = true
        }
      }
    } finally {
      state.sessionLookups -= 1
    }
  }

  async function start(tabId: string, repositoryPath: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null || state.settings?.localAuthorization === null
      || state.starting || state.stopping || state.startPendingConfirmation || state.stopPendingConfirmation
      || (state.session !== null && state.session.guestRunning !== false)) return
    state.starting = true
    state.error = null
    state.startError = null
    state.unavailable = null
    state.unavailableFromSessionLookup = false
    state.cancelRequested = false
    state.startBaselineGeneration = state.session?.generation ?? null
    ++state.sessionLookupGeneration
    const tasks = useBackgroundTasksStore()
    const taskId = tasks.begin({ kind: 'preview', repoPath: repositoryPath, identityKey: state.key,
      cancel: () => { state.cancelRequested = true } })
    try {
      const result = await startPreview({ repositoryPath, identity })
      if (!current(tabId, state) || state.identity !== identity) {
        if (result.kind === 'session' && identityMatches(result.value.identity, identity)) {
          await stopPreview(identity, result.value.generation).catch(() => undefined)
        }
        tasks.abandon(taskId)
        return
      }
      if (result.kind === 'unavailable') {
        state.startPendingConfirmation = !DEFINITIVE_START_REFUSALS.has(result.value)
        if (!state.startPendingConfirmation) state.startBaselineGeneration = null
        state.unavailable = result.value
        state.unavailableFromSessionLookup = false
        tasks.fail(taskId, PREVIEW_COPY.unavailableReason(result.value), null)
        return
      }
      if (!identityMatches(result.value.identity, identity)) {
        state.startPendingConfirmation = true
        state.unavailable = 'session'
        state.unavailableFromSessionLookup = true
        tasks.abandon(taskId)
        return
      }
      state.session = result.value
      state.startPendingConfirmation = false
      state.startBaselineGeneration = null
      state.stopPendingConfirmation = false
      state.unavailable = null
      state.unavailableFromSessionLookup = false
      if (state.cancelRequested) {
        state.starting = false
        await stop(tabId)
      }
      tasks.settle(taskId)
    } catch (reason: unknown) {
      if (current(tabId, state)) {
        if (reason instanceof IpcApiError) {
          state.startPendingConfirmation = false
          state.startBaselineGeneration = null
          state.startError = reason.ipcError
          state.unavailable = null
          state.unavailableFromSessionLookup = false
          if (MISSING_REPOSITORY_CODES.has(reason.ipcError.code)) {
            state.unavailable = 'repository'
          } else {
            state.error = reason.ipcError.message
          }
          tasks.fail(taskId, reason.ipcError.message, null)
        } else {
          state.startPendingConfirmation = true
          state.unavailable = 'session'
          state.unavailableFromSessionLookup = true
          tasks.fail(taskId, PREVIEW_COPY.error, null)
        }
      } else tasks.abandon(taskId)
    } finally {
      if (current(tabId, state)) {
        ++state.sessionLookupGeneration
        state.starting = false
        const queued = state.queuedOpen
        state.queuedOpen = null
        if (queued !== null) await open(tabId, queued.repositoryPath, queued.pullRequestId, queued.revision, queued.force)
      }
    }
  }

  async function stop(tabId: string): Promise<boolean> {
    const state = records.value[tabId]
    if (state === undefined) return false
    if (state.starting) { state.cancelRequested = true; return false }
    if (state.startPendingConfirmation || (state.session === null && state.unavailableFromSessionLookup)) {
      await refresh(tabId)
      if (!current(tabId, state) || state.startPendingConfirmation || state.unavailableFromSessionLookup) return false
      if (state.session === null && !state.stopPendingConfirmation) return true
    }
    const identity = state.identity
    const generation = state.session?.generation
    if (state.session?.phase === 'stopped' && state.session.guestRunning === false) return true
    if (generation === undefined && state.session === null && !state.stopPendingConfirmation
      && !state.loading && state.sessionLookups === 0
      && state.unavailable === null) return true
    if (generation === undefined && !state.stopPendingConfirmation && !state.loading && state.sessionLookups === 0
      && state.unavailable !== null && !state.unavailableFromSessionLookup) return true
    if (identity === null || generation === undefined || state.stopping) return false
    state.stopping = true
    state.stopPendingConfirmation = true
    ++state.sessionLookupGeneration
    try {
      const outcome = await stopPreview(identity, generation)
      if (!current(tabId, state) || state.identity !== identity || state.session?.generation !== generation) return false
      if (outcome.kind === 'session' && identityMatches(outcome.value.identity, identity)
        && outcome.value.generation === generation) {
        state.session = outcome.value
        if (outcome.value.phase === 'stopped' && outcome.value.guestRunning === false) {
          state.stopPendingConfirmation = false
          state.unavailable = null
          state.unavailableFromSessionLookup = false
          return true
        }
        return false
      }
      if (state.unavailable !== 'repository') state.unavailable = outcome.kind === 'unavailable' ? outcome.value : 'session'
      state.unavailableFromSessionLookup = false
      return false
    } catch (reason: unknown) {
      if (current(tabId, state) && state.session?.generation === generation) {
        if (repositoryFailure(reason)) state.unavailable = 'repository'
        else if (state.unavailable !== 'repository') state.unavailable = 'session'
        state.unavailableFromSessionLookup = false
      }
      return false
    } finally {
      if (current(tabId, state)) {
        ++state.sessionLookupGeneration
        state.stopping = false
      }
    }
  }

  return { records, open, refresh, start, stop }
})
