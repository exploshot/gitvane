import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'
import { approvePreviewConfiguration, exportPreviewConfiguration, getPreviewConfiguration, getPreviewSession, readPreviewConfigurationSource, resolvePreviewIdentity, savePreviewProposal, startPreview, stopPreview, writePreviewConfiguration } from '@/api/preview'
import { PREVIEW_COPY } from '@/constants/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { PreviewConfigurationSource, PreviewIdentity, PreviewProposal, PreviewProposalLayer, PreviewRejection, PreviewSession, PreviewSettings, PreviewUnavailable, ResolutionContext } from '@/types/generated/bindings'

export interface PreviewState {
  key: string
  revision: string
  identity: PreviewIdentity | null
  settings: PreviewSettings | null
  source: PreviewConfigurationSource | null
  context: ResolutionContext | null
  rejection: PreviewRejection | null
  draftText: string | null
  session: PreviewSession | null
  staleRevision: string | null
  unavailable: PreviewUnavailable | null
  error: string | null
  loading: boolean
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
      key, revision, identity: null, settings: null, source: null, context: null, rejection: null, draftText: null, session: null,
      staleRevision: force ? null : prior?.session?.identity.revision ?? prior?.staleRevision ?? null,
      unavailable: null, error: null, loading: false, starting: false, stopping: false, cancelRequested: false,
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
      const source = await readPreviewConfigurationSource(repositoryPath, resolved.value)
      if (!current(tabId, state)) return
      if (source.kind === 'unavailable') { state.unavailable = source.value; return }
      if (source.kind === 'rejected') { state.rejection = source.value; return }
      state.source = source.value.source
      state.context = source.value.context
      const configuration = await getPreviewConfiguration(resolved.value)
      if (!current(tabId, state)) return
      if (configuration.kind === 'unavailable' && configuration.value !== 'configuration') {
        state.unavailable = configuration.value
        return
      }
      if (configuration.kind === 'settings' && !identityMatches(configuration.value.identity, resolved.value)) {
        state.unavailable = 'configuration'
        return
      }
      if (source.value.source === 'file' || configuration.kind === 'unavailable') {
        await savePreviewProposal(resolved.value, source.value.layers, source.value.context)
        if (!current(tabId, state)) return
        const saved = await getPreviewConfiguration(resolved.value)
        if (!current(tabId, state)) return
        if (saved.kind === 'unavailable') { state.unavailable = saved.value; return }
        state.settings = saved.value
      } else {
        state.settings = configuration.value
      }
      if (state.settings === null) { state.unavailable = 'configuration'; return }
      if (state.source === 'detected') state.draftText = JSON.stringify(state.settings.proposal, null, 2)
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

  async saveDetectedDraft(tabId: string): Promise<void> {
    const state = records.value[tabId]
    if (state === undefined || state.source !== 'detected' || state.identity === null || state.context === null || state.draftText === null) return
    try {
      const proposal = JSON.parse(state.draftText) as PreviewProposal
      const layers: PreviewProposalLayer[] = [{ scope: { kind: 'repository' }, proposal }]
      await savePreviewProposal(state.identity, layers, state.context)
      const result = await getPreviewConfiguration(state.identity)
      if (!current(tabId, state)) return
      if (result.kind === 'unavailable') { state.unavailable = result.value; return }
      state.settings = result.value
      state.draftText = JSON.stringify(result.value.proposal, null, 2)
      state.error = null
    } catch {
      if (current(tabId, state)) state.error = PREVIEW_COPY.invalidDraft
    }
  }

  async approve(tabId: string): Promise<void> {
    const state = records.value[tabId]
    if (state === undefined || state.identity === null || state.settings === null
      || (state.source === 'detected' && state.draftText !== JSON.stringify(state.settings.proposal, null, 2))) return
    try {
      await approvePreviewConfiguration(state.identity)
      const result = await getPreviewConfiguration(state.identity)
      if (!current(tabId, state)) return
      if (result.kind === 'settings') state.settings = result.value
      else state.unavailable = result.value
      state.error = null
    } catch {
      if (current(tabId, state)) state.error = PREVIEW_COPY.approvalFailed
    }
  }

  async function exportDraft(tabId: string, repositoryPath: string): Promise<string | null> {
    const state = records.value[tabId]
    if (state === undefined || state.settings === null
      || (state.source === 'detected' && state.draftText !== JSON.stringify(state.settings.proposal, null, 2))) return null
    try {
      const yaml = await exportPreviewConfiguration(state.settings.proposal)
      const outcome = await writePreviewConfiguration(repositoryPath, state.settings.proposal)
      if (!current(tabId, state)) return null
      if (outcome.kind === 'rejected') { state.rejection = outcome.value; return null }
      if (outcome.kind === 'unavailable') { state.unavailable = outcome.value; return null }
      state.error = null
      return yaml
    } catch {
      if (current(tabId, state)) state.error = PREVIEW_COPY.exportFailed
      return null
    }
  }

  async function refresh(tabId: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null) return
    const observed = state.session
    const generation = state.session?.generation ?? null
    try {
      const outcome = await getPreviewSession(identity)
      if (!current(tabId, state) || state.identity !== identity || state.session !== observed) return
      if (outcome.kind === 'session' && (!identityMatches(outcome.value.identity, identity)
        || (generation !== null && outcome.value.generation < generation))) return
      if (state.settings === null && state.unavailable !== null) return
      if (outcome.kind === 'session') {
        state.session = outcome.value
        state.unavailable = null
      } else {
        state.session = null
        if (outcome.kind === 'unavailable' && outcome.value === 'session' && observed === null) return
        state.unavailable = outcome.kind === 'unavailable' ? outcome.value : 'session'
      }
    } catch {
      if (current(tabId, state) && state.session === observed) {
        state.session = null
        if (state.unavailable === null) state.unavailable = 'session'
      }
    }
  }

  async function start(tabId: string, repositoryPath: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null || state.settings?.localAuthorization == null || state.starting
      || (state.source === 'detected' && state.draftText !== JSON.stringify(state.settings.proposal, null, 2))) return
    state.starting = true
    state.error = null
    state.unavailable = null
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
        tasks.fail(taskId, PREVIEW_COPY.unavailableReason(result.value), null)
        return
      }
      if (!identityMatches(result.value.identity, identity)) { state.unavailable = 'session'; tasks.abandon(taskId); return }
      state.session = result.value
      if (state.cancelRequested) {
        state.starting = false
        await stop(tabId)
      }
      tasks.settle(taskId)
    } catch {
      if (current(tabId, state)) { state.unavailable = 'session'; tasks.fail(taskId, PREVIEW_COPY.error, null) }
      else tasks.abandon(taskId)
    } finally {
      if (current(tabId, state)) state.starting = false
    }
  }

  async function stop(tabId: string): Promise<void> {
    const state = records.value[tabId]
    if (state === undefined) return
    if (state.starting) { state.cancelRequested = true; return }
    const identity = state.identity
    const generation = state.session?.generation
    if (identity === null || generation === undefined || state.stopping) return
    state.stopping = true
    try {
      const outcome = await stopPreview(identity, generation)
      if (!current(tabId, state) || state.identity !== identity || state.session?.generation !== generation) return
      if (outcome.kind === 'session' && identityMatches(outcome.value.identity, identity)
        && outcome.value.generation === generation) state.session = outcome.value
      else { state.session = null; state.unavailable = 'session' }
    } catch {
      if (current(tabId, state) && state.session?.generation === generation) {
        state.session = null
        state.unavailable = 'session'
      }
    } finally {
      if (current(tabId, state)) state.stopping = false
    }
  }

  return { records, open, refresh, start, stop, saveDetectedDraft, approve, exportDraft }
})
