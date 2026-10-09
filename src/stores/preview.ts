import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'
import { getPreviewConfiguration, getPreviewSession, resolvePreviewIdentity, startPreview, stopPreview } from '@/api/preview'
import { PREVIEW_COPY } from '@/constants/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { PreviewIdentity, PreviewSession, PreviewSettings, PreviewUnavailable } from '@/types/generated/bindings'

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
  loading: boolean
  sessionLookups: number
  sessionLookupGeneration: number
  starting: boolean
  stopping: boolean
  cancelRequested: boolean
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
    const state = reactive<PreviewState>({
      key, revision, identity: null, settings: null, session: null,
      staleRevision: force ? null : prior?.session?.identity.revision ?? prior?.staleRevision ?? null,
      unavailable: null, unavailableFromSessionLookup: false, error: null, loading: false,
      sessionLookups: 0, sessionLookupGeneration: 0,
      starting: false, stopping: false, cancelRequested: false,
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
    } catch {
      if (current(tabId, state)) state.error = PREVIEW_COPY.error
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
      if (state.unavailable !== null && !state.unavailableFromSessionLookup) return
      if (outcome.kind === 'session' && (!identityMatches(outcome.value.identity, identity)
        || (generation !== null && outcome.value.generation < generation))) return
      if (outcome.kind === 'session') {
        state.session = outcome.value
        state.unavailable = null
        state.unavailableFromSessionLookup = false
      } else if (outcome.kind === 'absent') {
        state.session = null
        state.unavailable = null
        state.unavailableFromSessionLookup = false
      } else {
        state.session = null
        state.unavailable = outcome.value
        state.unavailableFromSessionLookup = true
      }
    } catch {
      if (current(tabId, state) && state.session === observed && state.sessionLookupGeneration === lookupGeneration
        && (state.unavailable === null || state.unavailableFromSessionLookup)) {
        state.session = null
        state.unavailable = 'session'
        state.unavailableFromSessionLookup = true
      }
    } finally {
      state.sessionLookups -= 1
    }
  }

  async function start(tabId: string, repositoryPath: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null || state.settings?.localAuthorization === null || state.starting) return
    state.starting = true
    state.error = null
    state.unavailable = null
    state.unavailableFromSessionLookup = false
    state.cancelRequested = false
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
        state.unavailable = result.value
        state.unavailableFromSessionLookup = false
        tasks.fail(taskId, PREVIEW_COPY.unavailableReason(result.value), null)
        return
      }
      if (!identityMatches(result.value.identity, identity)) {
        state.unavailable = 'session'
        state.unavailableFromSessionLookup = false
        tasks.abandon(taskId)
        return
      }
      state.session = result.value
      state.unavailable = null
      state.unavailableFromSessionLookup = false
      if (state.cancelRequested) {
        state.starting = false
        await stop(tabId)
      }
      tasks.settle(taskId)
    } catch {
      if (current(tabId, state)) {
        state.unavailable = 'session'
        state.unavailableFromSessionLookup = false
        tasks.fail(taskId, PREVIEW_COPY.error, null)
      } else tasks.abandon(taskId)
    } finally {
      if (current(tabId, state)) state.starting = false
    }
  }

  async function stop(tabId: string): Promise<boolean> {
    const state = records.value[tabId]
    if (state === undefined) return false
    if (state.starting) { state.cancelRequested = true; return false }
    const identity = state.identity
    const generation = state.session?.generation
    if (identity === null || generation === undefined || state.stopping) return false
    state.stopping = true
    try {
      const outcome = await stopPreview(identity, generation)
      if (!current(tabId, state) || state.identity !== identity || state.session?.generation !== generation) return false
      if (outcome.kind === 'session' && identityMatches(outcome.value.identity, identity)
        && outcome.value.generation === generation) {
        state.session = outcome.value
        return outcome.value.phase === 'stopped' && outcome.value.guestRunning === false
      }
      state.session = null
      state.unavailable = outcome.kind === 'unavailable' ? outcome.value : 'session'
      state.unavailableFromSessionLookup = false
      return false
    } catch {
      if (current(tabId, state) && state.session?.generation === generation) {
        state.session = null
        state.unavailable = 'session'
        state.unavailableFromSessionLookup = false
      }
      return false
    } finally {
      if (current(tabId, state)) state.stopping = false
    }
  }

  return { records, open, refresh, start, stop }
})
