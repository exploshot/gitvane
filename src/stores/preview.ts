import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'
import { PreviewApiError, approvePreviewConfiguration, authorizePreviewConfiguration, closePreviewWebview, exportPreviewConfiguration, focusPreviewInstance, getPreviewAdapter, getPreviewConfiguration, getPreviewSession, navigatePreview, openPreviewWebview, readPreviewConfigurationSource, resolvePreviewIdentity, revokePreviewAuthorization, savePreviewProposal, setPreviewViewport, startPreview, stopPreview, writePreviewConfiguration } from '@/api/preview'
import { IpcApiError } from '@/api/ipcResult'
import { PREVIEW_COPY } from '@/constants/preview'
import { REPOSITORY_LOSS_ERROR_CODES, REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore, type MessageInput } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import type { IpcError, PreviewAdapterSnapshot, PreviewBounds, PreviewConfigurationSource, PreviewIdentity, PreviewNavigation, PreviewProposal, PreviewProposalLayer, PreviewRejection, PreviewSession, PreviewSessionOutcome, PreviewSettings, PreviewUnavailable, ResolutionContext } from '@/types/generated/bindings'

export type PreviewRouteAvailability = 'available' | 'notFoundByProbe' | 'unknown' | 'unavailable'

export interface PreviewComparisonCopyRequest {
  tabId: string
  baseId: string
  headId: string
  repositoryPath: string | null
  pullRequestId: string | null
  baseRevision: string
  current: () => boolean
}

export interface PreviewState {
  key: string
  repositoryPath: string | null
  pullRequestId: string | null
  revision: string
  identity: PreviewIdentity | null
  settings: PreviewSettings | null
  source: PreviewConfigurationSource | null
  context: ResolutionContext | null
  status: PreviewStatus
  liveGeneration: number | null
  draftText: string | null
  draftRevision: number
  savedDraftRevision: number
  saveSequence: number
  savingDraft: boolean
  staleRevision: string | null
  error: string | null
  startError: IpcError | null
  sessionLookups: number
  sessionLookupGeneration: number
  unavailableFromSessionLookup: boolean
  startBaselineGeneration: number | null
  startPendingConfirmation: boolean
  stopPendingConfirmation: boolean
  starting: boolean
  stopping: boolean
  cancelRequested: boolean
  queuedOpen: { repositoryPath: string | null; pullRequestId: string | null; revision: string; force: boolean } | null
}

export type PreviewStatus =
  | { kind: 'loading' }
  | { kind: 'configured'; session: PreviewSession | null }
  | { kind: 'conflict' }
  | { kind: 'rejected'; reason: PreviewRejection }
  | { kind: 'authorization' }
  | { kind: 'unavailable'; reason: PreviewUnavailable }
  | { kind: 'none' }

export type PreviewStatusEvent =
  | { kind: 'read'; status: PreviewStatus }
  | { kind: 'poll'; outcome: { kind: 'session'; value: PreviewSession } | { kind: 'unavailable'; reason: PreviewUnavailable } | { kind: 'none' } | { kind: 'failed' } }
  | { kind: 'action'; outcome: { kind: 'session'; value: PreviewSession } | { kind: 'rejected'; reason: PreviewRejection } | { kind: 'unavailable'; reason: PreviewUnavailable } }

const PREVIEW_STATUS_PRECEDENCE = {
  loading: { read: 'replace', poll: 'keep', action: 'keep' },
  configured: { read: 'replace', poll: 'apply', action: 'apply' },
  conflict: { read: 'replace', poll: 'keep', action: 'keep' },
  rejected: { read: 'replace', poll: 'keep', action: 'keep' },
  authorization: { read: 'replace', poll: 'keep', action: 'keep' },
  unavailable: { read: 'replace', poll: 'recoverSession', action: 'keep' },
  none: { read: 'replace', poll: 'keep', action: 'keep' },
} as const

const INITIAL_DRAFT_REVISION = 0
const INITIAL_SAVE_SEQUENCE = 0
const STALE_DRAFT_CODE = 'preview_draft_stale'
const STALE_PROPOSAL_CODE = 'preview_proposal_stale'
const DEFINITIVE_START_REFUSALS = new Set<PreviewUnavailable>([
  'repository', 'pullRequest', 'configuration', 'authorization',
])
function repositoryFailure(reason: unknown): boolean {
  return (reason instanceof IpcApiError || reason instanceof PreviewApiError)
    && REPOSITORY_LOSS_ERROR_CODES.has(reason.ipcError.code)
}

function supersededSave(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'ipcError' in error
    && typeof error.ipcError === 'object' && error.ipcError !== null
    && 'code' in error.ipcError && error.ipcError.code === STALE_DRAFT_CODE
}

function staleProposal(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'ipcError' in error
    && typeof error.ipcError === 'object' && error.ipcError !== null
    && 'code' in error.ipcError && error.ipcError.code === STALE_PROPOSAL_CODE
}

function repositoryGrantRefused(error: unknown): boolean {
  return (error instanceof PreviewApiError || error instanceof IpcApiError)
    && error.ipcError.code === REPOSITORY_SESSION_ERROR_CODE
}

export function transitionPreviewStatus(status: PreviewStatus, event: PreviewStatusEvent): PreviewStatus {
  const precedence = PREVIEW_STATUS_PRECEDENCE[status.kind][event.kind]
  if (event.kind === 'read') return event.status
  if (precedence === 'keep') return status
  if (precedence === 'recoverSession') {
    return status.kind === 'unavailable' && status.reason === 'session'
      && event.kind === 'poll' && event.outcome.kind === 'session'
      ? { kind: 'configured', session: event.outcome.value } : status
  }
  const outcome = event.outcome
  if (outcome.kind === 'session') return { kind: 'configured', session: outcome.value }
  if (outcome.kind === 'rejected') return { kind: 'rejected', reason: outcome.reason }
  if (outcome.kind === 'unavailable') {
    if (event.kind === 'poll' && outcome.reason === 'session' && status.kind === 'configured' && status.session === null) return status
    return { kind: 'unavailable', reason: outcome.reason }
  }
  if (status.kind === 'configured' && status.session === null && outcome.kind === 'none') return status
  return { kind: 'unavailable', reason: 'session' }
}

function previewSession(status: PreviewStatus): PreviewSession | null {
  return status.kind === 'configured' ? status.session : null
}

function repositoryUnavailable(status: PreviewStatus | undefined): boolean {
  return status?.kind === 'unavailable' && status.reason === 'repository'
}

function repositoryFailureKey(tabId: string): string {
  return `preview:repository:${tabId}`
}

function previewFailureKey(tabId: string, operation: 'save-draft' | 'approve' | 'export' | 'refresh'): string {
  return JSON.stringify(['preview', tabId, operation])
}

function previewStopped(session: PreviewSession): boolean {
  return session.phase === 'stopped' && session.guestRunning === false
    && session.snapshotResidue === false && !session.cleanupError
}

function identityMatches(left: PreviewIdentity, right: PreviewIdentity): boolean {
  return left.repositoryIdentity === right.repositoryIdentity
    && left.providerRepositoryId === right.providerRepositoryId
    && left.pullRequestId === right.pullRequestId
    && left.revision === right.revision
}

function unsavedDraft(state: PreviewState): boolean {
  return state.source === 'detected' && state.settings !== null
    && (state.savingDraft || state.status.kind === 'conflict'
      || state.draftRevision !== state.savedDraftRevision
      || state.draftText !== JSON.stringify(state.settings.proposal, null, 2))
}

export function comparisonSessionActive(state: PreviewState | null): boolean {
  const session = state?.status?.kind === 'configured' ? state.status.session : null
  return state?.status?.kind === 'loading' || (state?.sessionLookups ?? 0) > 0
    || state?.starting === true || state?.stopping === true
    || state?.startPendingConfirmation === true || state?.stopPendingConfirmation === true
    || state?.unavailableFromSessionLookup === true || state?.liveGeneration != null || session?.guestRunning === true
    || session?.phase === 'running' || session?.phase === 'ready' || session?.phase === 'stopping'
}

export function comparisonCopyBlocked(state: PreviewState | null): boolean {
  return state === null || state.status?.kind === 'loading' || (state.sessionLookups ?? 0) > 0
    || state?.status?.kind === 'unavailable' || state?.status?.kind === 'rejected'
    || state?.status?.kind === 'conflict' || state?.error != null
}

export const usePreviewStore = defineStore('preview', () => {
  const records = ref<Record<string, PreviewState>>({})
  const activeNotices = new Map<string, Set<string>>()

  function clearNotice(tabId: string, subject: string): void {
    activeNotices.delete(JSON.stringify([tabId, subject]))
  }

  function publishPanelNotice(tabId: string, subject: string, message: string, detail?: string): void {
    const messages = useMessagesStore()
    const identity = { kind: 'preview' as const, subject: JSON.stringify([tabId, subject]) }
    const signature = JSON.stringify([message, detail])
    const active = activeNotices.get(identity.subject)
    if (active?.has(signature) && messages.items.some(item => item.identity.kind === identity.kind
      && item.identity.subject === identity.subject && item.text === message && item.detail === detail)) return
    messages.add({ key: JSON.stringify(['preview-panel', tabId, subject]), identity,
      severity: 'warning', source: PREVIEW_COPY.title, text: message, detail })
    activeNotices.set(identity.subject, new Set([...(active ?? []), signature]))
  }

  function publishComparisonNotice(tabId: string, subject: string, message: string,
    severity: 'warning' | 'error', repoPath: string | null, action?: MessageInput['action']): void {
    const messages = useMessagesStore()
    const identity = { kind: 'preview' as const, subject: JSON.stringify([tabId, subject]) }
    const signature = JSON.stringify([message, severity])
    const active = activeNotices.get(identity.subject)
    const previous = messages.items.find(item => item.identity.kind === identity.kind
      && item.identity.subject === identity.subject && item.text === message && item.severity === severity)
    if (active?.has(signature) && previous !== undefined) {
      if (action !== undefined) {
        previous.action = action
        useToastStore().update({ key: previous.key, kind: severity, message, action, journaled: true })
      }
      return
    }
    if (severity === 'error') useBackgroundTasksStore().recordFailure({ kind: 'component-progress',
      repoPath, subject: PREVIEW_COPY.compare, identityKey: `${tabId}:${subject}` }, message, null, false)
    messages.add({ key: JSON.stringify(['preview-comparison', tabId, subject]), identity,
      severity, source: PREVIEW_COPY.compare, text: message, action })
    activeNotices.set(identity.subject, new Set([...(active ?? []), signature]))
  }

  function inspectSelectedSource(tabId: string, selectedPath: string | null | undefined,
    selectedSourceAbsent: boolean | undefined): void {
    if (selectedSourceAbsent === true && selectedPath != null) publishPanelNotice(tabId,
      `source:${selectedPath}`, PREVIEW_COPY.sourceAbsentAtRevision(selectedPath), selectedPath)
    else if (selectedPath != null) clearNotice(tabId, `source:${selectedPath}`)
  }

  function inspectStaleRevision(tabId: string, stale: boolean): void {
    if (stale) publishPanelNotice(tabId, 'stale', PREVIEW_COPY.stale)
    else clearNotice(tabId, 'stale')
  }

  function inspectPanelBounds(tabId: string, bounds: PreviewBounds | null): boolean {
    if (bounds !== null) { clearNotice(tabId, 'browser'); return true }
    publishPanelNotice(tabId, 'browser', PREVIEW_COPY.browserUnavailable)
    return false
  }

  async function setPanelViewport(tabId: string, sessionId: string, bounds: PreviewBounds | null, owner: number): Promise<void> {
    try { await setPreviewViewport(sessionId, bounds, owner); clearNotice(tabId, 'browser') }
    catch (reason: unknown) {
      publishPanelNotice(tabId, 'browser', PREVIEW_COPY.browserUnavailable)
      throw reason
    }
  }

  async function openPanelBrowser(tabId: string, sessionId: string, owner: number, changedPaths: string[],
    current: () => boolean): Promise<void> {
    try { await openPreviewWebview(sessionId, owner, changedPaths); if (current()) clearNotice(tabId, 'browser') }
    catch (reason: unknown) {
      if (current()) publishPanelNotice(tabId, 'browser', PREVIEW_COPY.browserUnavailable)
      throw reason
    }
  }

  async function closePanelBrowser(tabId: string, sessionId: string, owner: number): Promise<void> {
    try { await closePreviewWebview(sessionId, owner); clearNotice(tabId, 'browser') }
    catch (reason: unknown) {
      publishPanelNotice(tabId, 'browser', PREVIEW_COPY.browserUnavailable)
      throw reason
    }
  }

  async function navigatePanelRoute(tabId: string, sessionId: string | null, path: string,
    current: () => boolean): Promise<PreviewRouteAvailability> {
    let availability: PreviewRouteAvailability
    try { availability = sessionId === null ? 'unavailable' : await navigatePreview(sessionId, { route: { path } }) }
    catch { availability = 'unavailable' }
    if (current()) {
      if (availability === 'available') clearNotice(tabId, `route:${path}`)
      else publishPanelNotice(tabId, `route:${path}`,
        availability === 'notFoundByProbe' ? PREVIEW_COPY.routeNotFoundByProbe(path)
          : availability === 'unknown' ? PREVIEW_COPY.routeUnknown : PREVIEW_COPY.routeUnavailable, path)
    }
    return availability
  }

  async function navigatePanel(tabId: string, sessionId: string, direction: PreviewNavigation): Promise<void> {
    try { await navigatePreview(sessionId, direction); clearNotice(tabId, 'browser') }
    catch (reason: unknown) {
      publishPanelNotice(tabId, 'browser', PREVIEW_COPY.browserUnavailable)
      throw reason
    }
  }

  async function readPanelAdapter(tabId: string, sessionId: string, changedPaths: string[] | null | undefined,
    changedPathsComplete: boolean | undefined, projectRoot: string | null | undefined,
    current: () => boolean): Promise<PreviewAdapterSnapshot | null> {
    let adapter: PreviewAdapterSnapshot
    try { adapter = await getPreviewAdapter(sessionId, changedPaths ?? null) }
    catch {
      if (current()) publishPanelNotice(tabId, 'adapter', PREVIEW_COPY.adapterUnavailable)
      return null
    }
    if (!current()) return adapter
    if (adapter.status === 'error' || adapter.status === 'unavailable' || adapter.status === 'unsupported') {
      publishPanelNotice(tabId, 'adapter', adapter.status === 'error' ? PREVIEW_COPY.adapterError
        : adapter.status === 'unsupported' ? PREVIEW_COPY.adapterUnsupported : PREVIEW_COPY.adapterUnavailable)
    } else clearNotice(tabId, 'adapter')
    if (adapter.status === 'available' && (adapter.adapterName === 'vue'
      && (changedPaths == null || changedPathsComplete === false)
      || adapter.adapterName === 'svelte' && (changedPathsComplete !== true || changedPaths == null)
      || adapter.adapterName !== 'svelte' && changedPaths === null)) {
      publishPanelNotice(tabId, 'changed-files', PREVIEW_COPY.adapterChangedFilesUnavailable)
    } else clearNotice(tabId, 'changed-files')
    if (adapter.adapterName === 'svelte' && projectRoot == null) {
      publishPanelNotice(tabId, 'project-root', PREVIEW_COPY.adapterUnavailable)
    } else clearNotice(tabId, 'project-root')
    return adapter
  }

  async function focusPanelInstance(tabId: string, sessionId: string, instanceId: string): Promise<void> {
    try { await focusPreviewInstance(sessionId, instanceId); clearNotice(tabId, 'adapter') }
    catch (reason: unknown) {
      publishPanelNotice(tabId, 'adapter', PREVIEW_COPY.adapterUnavailable)
      throw reason
    }
  }

  function inspectComparison(tabId: string, repoPath: string | null, stale: boolean): void {
    if (stale) publishComparisonNotice(tabId, 'stale-pair', PREVIEW_COPY.stalePair, 'warning', repoPath)
    else clearNotice(tabId, 'stale-pair')
  }

  async function stopComparison(tabId: string, repoPath: string | null, targets: readonly string[],
    retry?: () => Promise<void>): Promise<boolean[]> {
    const results = await Promise.allSettled(targets.map(id => usePreviewStore().stop(id)))
    const stopped = results.map(result => result.status === 'fulfilled' && result.value)
    const repositoryFailures = new Set(useMessagesStore().items.map(item => item.key))
    if (targets.some((id, index) => !stopped[index]
      && !(repositoryUnavailable(records.value[id]?.status) && repositoryFailures.has(repositoryFailureKey(id))))) {
      publishComparisonNotice(tabId, 'stop', PREVIEW_COPY.stopRequired, 'error', repoPath, {
        label: PREVIEW_COPY.retryStop,
        disabled: () => targets.every(id => records.value[id] === undefined),
        run: async () => {
          if (retry === undefined) await stopComparison(tabId, repoPath, targets)
          else await retry()
        },
      })
    } else if (stopped.length > 0 && stopped.every(Boolean)) {
      clearNotice(tabId, 'stop')
      useMessagesStore().dismissKey(JSON.stringify(['preview-comparison', tabId, 'stop']))
      useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
        subject: PREVIEW_COPY.compare, identityKey: `${tabId}:stop` })
    }
    return stopped
  }

  async function copyComparisonConfiguration(request: PreviewComparisonCopyRequest): Promise<'copied' | 'failed' | 'cancelled'> {
    const { tabId, baseId, headId, repositoryPath, pullRequestId, baseRevision, current } = request
    const before = records.value[baseId]
    const identity = before?.identity
    const source = records.value[headId]?.settings
    if (identity == null || identity.revision !== baseRevision || source == null || !current()
      || comparisonCopyBlocked(before ?? null)) return 'cancelled'
    const failed = (): 'failed' => {
      publishComparisonNotice(tabId, 'copy-configuration', PREVIEW_COPY.copyConfigurationFailed, 'error', repositoryPath)
      return 'failed'
    }
    const layers: PreviewProposalLayer[] = [{ scope: { kind: 'repository' }, proposal: source.proposal }]
    const context: ResolutionContext = { branchName: null, worktreeIdentity: null }
    try {
      if (comparisonSessionActive(before ?? null)) {
        const repositoryMessageCount = useMessagesStore().items.find(item =>
          item.key === repositoryFailureKey(baseId))?.count ?? 0
        const stopped = await usePreviewStore().stop(baseId)
        if (!current()) return 'cancelled'
        if (!stopped || comparisonSessionActive(records.value[baseId] ?? null)
          || comparisonCopyBlocked(records.value[baseId] ?? null)) {
          const repositoryFailurePublished = useMessagesStore().items.some(item =>
            item.key === repositoryFailureKey(baseId) && item.count > repositoryMessageCount)
          return repositoryFailurePublished ? 'failed' : failed()
        }
      }
      if (comparisonCopyBlocked(records.value[baseId] ?? null)) return failed()
      await savePreviewProposal(identity, layers, context, before?.settings?.proposalSha256 ?? null)
      if (!current()) return 'cancelled'
      if (comparisonCopyBlocked(records.value[baseId] ?? null)
        || comparisonSessionActive(records.value[baseId] ?? null)) return failed()
      if (source.localAuthorization === null) await revokePreviewAuthorization(identity)
      else await authorizePreviewConfiguration(identity, source.localAuthorization)
      if (!current()) return 'cancelled'
      const reloadMessageCounts = new Map(useMessagesStore().items.map(item => [item.id, item.count]))
      await usePreviewStore().open(baseId, repositoryPath, pullRequestId, baseRevision, true)
      if (!current()) return 'cancelled'
      const reloadKey = JSON.stringify([repositoryPath, pullRequestId, baseRevision])
      const reloadTaskSubject = JSON.stringify([repositoryPath, null, reloadKey])
      const reloadFailurePublished = useMessagesStore().items.some(item =>
        item.count > (reloadMessageCounts.get(item.id) ?? 0)
        && (item.key === repositoryFailureKey(baseId)
          || item.key === previewFailureKey(baseId, 'refresh')
          || item.identity.kind === 'preview' && item.identity.subject === reloadTaskSubject))
      const refreshed = records.value[baseId]
      if (refreshed === undefined || refreshed.identity === null || refreshed.settings === null
        || refreshed.error !== null
        || refreshed.status.kind === 'unavailable' || refreshed.status.kind === 'rejected'
        || refreshed.status.kind === 'authorization' || refreshed.status.kind === 'conflict'
        || !identityMatches(refreshed.identity, identity)
        || JSON.stringify(refreshed.settings.proposal) !== JSON.stringify(source.proposal)
        || JSON.stringify(refreshed.settings.localAuthorization) !== JSON.stringify(source.localAuthorization)) {
        return reloadFailurePublished ? 'failed' : failed()
      }
      clearNotice(tabId, 'copy-configuration')
      return 'copied'
    } catch {
      return current() ? failed() : 'cancelled'
    }
  }

  function publishRepositoryFailure(tabId: string): void {
    useMessagesStore().add({ key: repositoryFailureKey(tabId),
      severity: 'error', source: PREVIEW_COPY.title, text: PREVIEW_COPY.unavailableReason('repository') })
  }

  function publishPreviewFailure(tabId: string, operation: 'save-draft' | 'approve' | 'export' | 'refresh', message: string): void {
    useMessagesStore().add({ key: previewFailureKey(tabId, operation),
      severity: 'error', source: PREVIEW_COPY.title, text: message })
  }

  function dismissPreviewFailure(tabId: string, operation: 'save-draft' | 'approve' | 'export' | 'refresh'): void {
    useMessagesStore().dismissKey(previewFailureKey(tabId, operation))
  }

  function readUnavailable(tabId: string, state: PreviewState, reason: PreviewUnavailable): void {
    state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'unavailable', reason } })
    if (reason === 'repository') publishRepositoryFailure(tabId)
  }

  function current(tabId: string, state: PreviewState): boolean {
    return records.value[tabId] === state
  }

  function latestSave(tabId: string, state: PreviewState, sequence: number): boolean {
    return current(tabId, state) && state.saveSequence === sequence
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
      || (prior?.liveGeneration !== null && prior?.liveGeneration !== undefined)
      || (prior?.status.kind === 'configured' && prior.status.session !== null
        && prior.status.session.guestRunning !== false)) {
      if (!await stop(tabId)) return
    }
    if (records.value[tabId] !== prior) return
    const staleRevision = force || prior === undefined ? null : previewSession(prior.status)?.identity.revision ?? prior.staleRevision
    const state = reactive<PreviewState>({
      key, repositoryPath, pullRequestId, revision, identity: null, settings: null, source: null, context: null,
      status: { kind: 'loading' }, liveGeneration: null, draftText: null,
      draftRevision: INITIAL_DRAFT_REVISION, savedDraftRevision: INITIAL_DRAFT_REVISION,
      saveSequence: INITIAL_SAVE_SEQUENCE, savingDraft: false,
      staleRevision,
      error: null, startError: null, sessionLookups: 0, sessionLookupGeneration: 0, unavailableFromSessionLookup: false,
      startBaselineGeneration: null, startPendingConfirmation: false, stopPendingConfirmation: false,
      starting: false, stopping: false, cancelRequested: false, queuedOpen: null,
    })
    records.value[tabId] = state
    if (repositoryPath === null) { readUnavailable(tabId, state, 'repository'); return }
    if (pullRequestId === null) { state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'unavailable', reason: 'pullRequest' } }); return }
    const tasks = useBackgroundTasksStore()
    const taskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'preview', repoPath: repositoryPath, identityKey: key, detail: PREVIEW_COPY.loading })
    try {
      const resolved = await resolvePreviewIdentity(repositoryPath, pullRequestId, revision)
      if (!current(tabId, state)) return
      if (resolved.kind === 'unavailable') { readUnavailable(tabId, state, resolved.value); return }
      state.identity = resolved.value
      const source = await readPreviewConfigurationSource(repositoryPath, resolved.value)
      if (!current(tabId, state)) return
      if (source.kind === 'unavailable') { readUnavailable(tabId, state, source.value); return }
      if (source.kind === 'rejected') { state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'rejected', reason: source.value } }); return }
      state.source = source.value.source
      state.context = source.value.context
      const configuration = await getPreviewConfiguration(resolved.value)
      if (!current(tabId, state)) return
      if (configuration.kind === 'unavailable' && configuration.value !== 'configuration') {
        readUnavailable(tabId, state, configuration.value)
        return
      }
      if (configuration.kind === 'settings' && !identityMatches(configuration.value.identity, resolved.value)) {
        state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'unavailable', reason: 'configuration' } })
        return
      }
      if (source.value.source === 'file' || configuration.kind === 'unavailable') {
        const savedDigest = await savePreviewProposal(resolved.value, source.value.layers, source.value.context,
          configuration.kind === 'settings' ? configuration.value.proposalSha256 : null)
        if (!current(tabId, state)) return
        const saved = await getPreviewConfiguration(resolved.value)
        if (!current(tabId, state)) return
        if (saved.kind === 'unavailable') { readUnavailable(tabId, state, saved.value); return }
        state.settings = saved.value
        if (saved.value.proposalSha256 !== savedDigest || !identityMatches(saved.value.identity, resolved.value)) {
          if (state.source === 'detected') state.draftText = JSON.stringify(source.value.proposal, null, 2)
          state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'conflict' } })
          return
        }
      } else {
        state.settings = configuration.value
      }
      if (state.settings === null) { state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'unavailable', reason: 'configuration' } }); return }
      useMessagesStore().dismissKey(repositoryFailureKey(tabId))
      if (state.source === 'detected') state.draftText = JSON.stringify(state.settings.proposal, null, 2)
      state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'configured', session: null } })
      await refresh(tabId)
    } catch (error) {
      if (current(tabId, state)) {
        if (repositoryGrantRefused(error)) {
          state.error = PREVIEW_COPY.repositoryAuthorization
          state.status = { kind: 'authorization' }
        } else if (repositoryFailure(error)) {
          state.status = { kind: 'unavailable', reason: 'repository' }
          publishRepositoryFailure(tabId)
        } else {
          state.error = PREVIEW_COPY.error
          state.status = transitionPreviewStatus(state.status, { kind: 'read', status: {
            kind: 'unavailable', reason: state.identity === null ? 'repository' : 'configuration',
          } })
        }
      }
    } finally {
      if (current(tabId, state)) {
        if (state.error === null) tasks.settle(taskId)
        else tasks.fail(taskId, state.error, null)
      } else tasks.abandon(taskId)
    }
  }

  function editDraft(tabId: string, draftText: string): void {
    const state = records.value[tabId]
    if (state === undefined || state.source !== 'detected' || state.draftText === draftText) return
    state.draftText = draftText
    ++state.draftRevision
  }

  async function saveDetectedDraft(tabId: string): Promise<void> {
    const state = records.value[tabId]
    if (state === undefined || state.source !== 'detected' || state.identity === null || state.context === null || state.draftText === null) return
    const sequence = ++state.saveSequence
    state.savingDraft = true
    try {
      const proposal = JSON.parse(state.draftText) as PreviewProposal
      const draftRevision = state.draftRevision
      const layers: PreviewProposalLayer[] = [{ scope: { kind: 'repository' }, proposal }]
      const savedDigest = await savePreviewProposal(state.identity, layers, state.context, state.settings?.proposalSha256 ?? null)
      if (!latestSave(tabId, state, sequence)) return
      const result = await getPreviewConfiguration(state.identity)
      if (!latestSave(tabId, state, sequence)) return
      if (result.kind === 'unavailable') { readUnavailable(tabId, state, result.value); return }
      state.settings = result.value
      if (result.value.proposalSha256 !== savedDigest || !identityMatches(result.value.identity, state.identity)) {
        state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'conflict' } })
        state.error = null
        return
      }
      if (state.draftRevision === draftRevision) {
        state.draftText = JSON.stringify(result.value.proposal, null, 2)
        state.savedDraftRevision = draftRevision
      }
      state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'configured', session: previewSession(state.status) } })
      state.error = null
      dismissPreviewFailure(tabId, 'save-draft')
    } catch (error) {
      if (latestSave(tabId, state, sequence)) {
        if (supersededSave(error)) {
          state.error = null
          try {
            const result = await getPreviewConfiguration(state.identity)
            if (latestSave(tabId, state, sequence)) {
              if (result.kind === 'settings') {
                state.settings = result.value
                state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'configured', session: previewSession(state.status) } })
              }
              else readUnavailable(tabId, state, result.value)
            }
          } catch {
            if (latestSave(tabId, state, sequence)) {
              state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'unavailable', reason: 'configuration' } })
              publishPreviewFailure(tabId, 'save-draft', PREVIEW_COPY.invalidDraft)
            }
          }
        } else {
          state.error = PREVIEW_COPY.invalidDraft
          state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'rejected', reason: 'invalidConfiguration' } })
          publishPreviewFailure(tabId, 'save-draft', state.error)
        }
      }
    } finally {
      if (latestSave(tabId, state, sequence)) state.savingDraft = false
    }
  }

  async function approve(tabId: string): Promise<void> {
    const state = records.value[tabId]
    if (state === undefined || state.status.kind !== 'configured' || state.identity === null || state.settings === null
      || unsavedDraft(state)) return
    try {
      await approvePreviewConfiguration(state.identity, state.settings.proposalSha256)
      const result = await getPreviewConfiguration(state.identity)
      if (!current(tabId, state)) return
      if (result.kind === 'settings') {
        state.settings = result.value
        state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'configured', session: previewSession(state.status) } })
      } else readUnavailable(tabId, state, result.value)
      state.error = null
      dismissPreviewFailure(tabId, 'approve')
    } catch (error) {
      if (current(tabId, state)) {
        if (staleProposal(error)) {
          state.error = null
          state.status = transitionPreviewStatus(state.status, { kind: 'read', status: { kind: 'conflict' } })
        } else {
          state.error = PREVIEW_COPY.approvalFailed
          state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: 'authorization' } })
          publishPreviewFailure(tabId, 'approve', state.error)
        }
      }
    }
  }

  async function exportDraft(tabId: string, repositoryPath: string): Promise<string | null> {
    const state = records.value[tabId]
    if (state === undefined || state.status.kind !== 'configured' || state.settings === null
      || unsavedDraft(state)) return null
    try {
      const yaml = await exportPreviewConfiguration(state.settings.proposal)
      const outcome = await writePreviewConfiguration(repositoryPath, state.settings.proposal)
      if (!current(tabId, state)) return null
      if (outcome.kind === 'rejected') { state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'rejected', reason: outcome.value } }); return null }
      if (outcome.kind === 'unavailable') {
        state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: outcome.value } })
        if (outcome.value === 'repository') publishRepositoryFailure(tabId)
        return null
      }
      state.error = null
      dismissPreviewFailure(tabId, 'export')
      return yaml
    } catch {
      if (current(tabId, state)) {
        state.error = PREVIEW_COPY.exportFailed
        state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: 'configuration' } })
        publishPreviewFailure(tabId, 'export', state.error)
      }
      return null
    }
  }

  async function refresh(tabId: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null) return
    const observed = previewSession(state.status)
    const generation = state.liveGeneration ?? observed?.generation ?? null
    state.sessionLookups += 1
    const lookupGeneration = ++state.sessionLookupGeneration
    try {
      let outcome: PreviewSessionOutcome
      if (state.repositoryPath !== null && state.pullRequestId !== null) {
        const admission = await resolvePreviewIdentity(state.repositoryPath, state.pullRequestId, state.revision)
        outcome = admission.kind === 'unavailable'
          ? { kind: 'unavailable', value: admission.value }
          : identityMatches(admission.value, identity)
            ? await getPreviewSession(identity)
            : { kind: 'unavailable', value: 'repository' }
      } else outcome = await getPreviewSession(identity)
      if (!current(tabId, state) || state.identity !== identity || previewSession(state.status) !== observed
        || state.sessionLookupGeneration !== lookupGeneration) return
      if (state.status.kind !== 'configured' && !state.unavailableFromSessionLookup) return
      if (state.starting && (outcome.kind !== 'unavailable' || outcome.value !== 'repository')) return
      if (outcome.kind === 'session' && (!identityMatches(outcome.value.identity, identity)
        || (generation !== null && outcome.value.generation < generation))) return
      if (outcome.kind === 'session' && state.startPendingConfirmation
        && state.startBaselineGeneration !== null
        && outcome.value.generation <= state.startBaselineGeneration) return
      if (outcome.kind === 'session') {
        state.liveGeneration = previewStopped(outcome.value) ? null : outcome.value.generation
        if (state.startError !== null && (observed === null || outcome.value.generation > observed.generation)) {
          state.error = null
          state.startError = null
        }
        state.startPendingConfirmation = false
        state.startBaselineGeneration = null
        if (previewStopped(outcome.value)) state.stopPendingConfirmation = false
      }
      if (outcome.kind === 'absent') {
        if (!state.stopPendingConfirmation) {
          state.status = { kind: 'configured', session: null }
          state.startPendingConfirmation = false
          state.startBaselineGeneration = null
          state.unavailableFromSessionLookup = false
        }
      } else if (outcome.kind === 'unavailable' && outcome.value === 'repository') {
        state.status = { kind: 'unavailable', reason: 'repository' }
        state.unavailableFromSessionLookup = true
        publishRepositoryFailure(tabId)
      } else if (state.unavailableFromSessionLookup && outcome.kind !== 'unavailable') {
        state.status = { kind: 'configured', session: outcome.kind === 'session' ? outcome.value : null }
        state.unavailableFromSessionLookup = false
      } else {
        state.status = transitionPreviewStatus(state.status, { kind: 'poll', outcome: outcome.kind === 'session'
          ? { kind: 'session', value: outcome.value }
          : outcome.kind === 'unavailable' ? { kind: 'unavailable', reason: outcome.value } : { kind: 'none' } })
        if (outcome.kind === 'unavailable' && state.status.kind === 'unavailable') state.unavailableFromSessionLookup = true
      }
      if (outcome.kind === 'unavailable' && outcome.value === 'repository' && state.liveGeneration !== null) {
        await stop(tabId)
      }
      if (outcome.kind === 'session' || outcome.kind === 'absent') {
        dismissPreviewFailure(tabId, 'refresh')
        useMessagesStore().dismissKey(repositoryFailureKey(tabId))
      }
    } catch (error) {
      if (current(tabId, state) && previewSession(state.status) === observed
        && state.sessionLookupGeneration === lookupGeneration
        && (state.status.kind !== 'unavailable' || state.unavailableFromSessionLookup)) {
        if (repositoryGrantRefused(error)) {
          state.status = { kind: 'authorization' }
          state.unavailableFromSessionLookup = false
        } else if (repositoryFailure(error) || (error instanceof PreviewApiError && REPOSITORY_LOSS_ERROR_CODES.has(error.ipcError.code))) {
          state.status = { kind: 'unavailable', reason: 'repository' }
          state.unavailableFromSessionLookup = true
          publishRepositoryFailure(tabId)
          if (state.liveGeneration !== null) await stop(tabId)
        } else {
          state.status = transitionPreviewStatus(state.status, { kind: 'poll', outcome: { kind: 'failed' } })
          if (state.status.kind === 'unavailable') state.unavailableFromSessionLookup = true
          publishPreviewFailure(tabId, 'refresh', PREVIEW_COPY.error)
        }
      }
    } finally {
      state.sessionLookups -= 1
    }
  }

  async function start(tabId: string, repositoryPath: string): Promise<void> {
    const state = records.value[tabId]
    const identity = state?.identity
    if (state === undefined || identity === null || state.status.kind !== 'configured' || state.settings?.localAuthorization == null || state.starting
      || state.stopping || state.startPendingConfirmation || state.stopPendingConfirmation
      || (state.status.session !== null && state.status.session.guestRunning !== false)
      || unsavedDraft(state)) return
    state.starting = true
    state.error = null
    state.cancelRequested = false
    state.startError = null
    state.unavailableFromSessionLookup = false
    state.startBaselineGeneration = state.status.session?.generation ?? null
    ++state.sessionLookupGeneration
    const tasks = useBackgroundTasksStore()
    const taskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'preview', repoPath: repositoryPath, identityKey: state.key,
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
        state.status = state.unavailableFromSessionLookup
          ? { kind: 'unavailable', reason: result.value }
          : transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: result.value } })
        state.unavailableFromSessionLookup = state.startPendingConfirmation
        if (result.value === 'repository') publishRepositoryFailure(tabId)
        tasks.fail(taskId, PREVIEW_COPY.unavailableReason(result.value), null, result.value !== 'repository')
        return
      }
      if (!identityMatches(result.value.identity, identity)) {
        state.startPendingConfirmation = true
        state.status = state.unavailableFromSessionLookup
          ? { kind: 'unavailable', reason: 'session' }
          : transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: 'session' } })
        state.unavailableFromSessionLookup = true
        tasks.abandon(taskId)
        return
      }
      if (repositoryUnavailable(state.status)) {
        state.liveGeneration = result.value.generation
        state.starting = false
        await stop(tabId)
        tasks.settle(taskId)
        return
      }
      if (state.unavailableFromSessionLookup) {
        state.status = { kind: 'configured', session: result.value }
        state.unavailableFromSessionLookup = false
      } else state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'session', value: result.value } })
      state.liveGeneration = result.value.generation
      state.startPendingConfirmation = false
      state.startBaselineGeneration = null
      state.stopPendingConfirmation = false
      if (state.cancelRequested) {
        state.starting = false
        await stop(tabId)
      }
      tasks.settle(taskId)
    } catch (error) {
      if (current(tabId, state)) {
        if (error instanceof IpcApiError || error instanceof PreviewApiError) {
          state.startPendingConfirmation = false
          state.startBaselineGeneration = null
          state.startError = error.ipcError
          state.unavailableFromSessionLookup = false
          state.status = error.ipcError.code === REPOSITORY_SESSION_ERROR_CODE
            ? { kind: 'authorization' }
            : REPOSITORY_LOSS_ERROR_CODES.has(error.ipcError.code)
              ? { kind: 'unavailable', reason: 'repository' } : state.status
          state.error = REPOSITORY_LOSS_ERROR_CODES.has(error.ipcError.code) ? null : error.ipcError.message
          if (REPOSITORY_LOSS_ERROR_CODES.has(error.ipcError.code)) publishRepositoryFailure(tabId)
          tasks.fail(taskId, error.ipcError.message, null, !REPOSITORY_LOSS_ERROR_CODES.has(error.ipcError.code))
        } else {
          state.startPendingConfirmation = true
          state.status = state.unavailableFromSessionLookup
            ? { kind: 'unavailable', reason: 'session' }
            : transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: 'session' } })
          state.unavailableFromSessionLookup = true
          tasks.fail(taskId, PREVIEW_COPY.error, null)
        }
      }
      else tasks.abandon(taskId)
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
    if (state.startPendingConfirmation || (previewSession(state.status) === null && state.unavailableFromSessionLookup
      && state.liveGeneration === null)) {
      await refresh(tabId)
      if (!current(tabId, state) || state.startPendingConfirmation || state.unavailableFromSessionLookup) return false
      if (previewSession(state.status) === null && !state.stopPendingConfirmation) return true
    }
    const identity = state.identity
    const knownSession = previewSession(state.status)
    if (knownSession !== null && previewStopped(knownSession) && state.liveGeneration === null
      && !state.startPendingConfirmation && !state.stopPendingConfirmation) return true
    const generation = state.liveGeneration ?? previewSession(state.status)?.generation
    if (generation === undefined && !state.stopPendingConfirmation && !state.startPendingConfirmation
      && state.sessionLookups === 0) return true
    if (identity === null || generation === undefined || state.stopping) return false
    if (state.liveGeneration === null) state.liveGeneration = generation
    state.stopping = true
    state.stopPendingConfirmation = true
    ++state.sessionLookupGeneration
    try {
      const outcome = await stopPreview(identity, generation)
      if (!current(tabId, state) || state.identity !== identity || (state.liveGeneration !== null && state.liveGeneration !== generation)) return false
      if (outcome.kind === 'session' && identityMatches(outcome.value.identity, identity)
        && outcome.value.generation === generation) {
        if (previewStopped(outcome.value)) {
          state.liveGeneration = null
          state.stopPendingConfirmation = false
          state.unavailableFromSessionLookup = false
        }
        if (state.status.kind !== 'unavailable' || state.status.reason !== 'repository') {
          state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'session', value: outcome.value } })
        }
        return previewStopped(outcome.value)
      }
      if (state.status.kind !== 'unavailable' || state.status.reason !== 'repository') {
        state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: outcome.kind === 'unavailable' ? outcome.value : 'session' } })
        if (outcome.kind === 'unavailable' && outcome.value === 'repository'
          && state.status.kind === 'unavailable' && state.status.reason === 'repository') publishRepositoryFailure(tabId)
      }
      return false
    } catch {
      if (current(tabId, state) && (state.liveGeneration === generation || previewSession(state.status)?.generation === generation)
        && (state.status.kind !== 'unavailable' || state.status.reason !== 'repository')) {
        state.status = transitionPreviewStatus(state.status, { kind: 'action', outcome: { kind: 'unavailable', reason: 'session' } })
      }
      return false
    } finally {
      if (current(tabId, state)) {
        ++state.sessionLookupGeneration
        state.stopping = false
      }
    }
  }

  return { records, open, refresh, start, stop, editDraft, saveDetectedDraft, approve, exportDraft,
    inspectSelectedSource, inspectStaleRevision, inspectPanelBounds, setPanelViewport, openPanelBrowser,
    closePanelBrowser, navigatePanelRoute, navigatePanel, readPanelAdapter, focusPanelInstance, inspectComparison,
    stopComparison, copyComparisonConfiguration }
})
