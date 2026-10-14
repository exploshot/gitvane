import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'

import { repositoryPathSegment } from '@/composables/useRepositoryPath'
import { isRecord } from '@/composables/validation'
import { HISTORY_PURGE_COPY, HISTORY_PURGE_JOB_PREFIX, HISTORY_PURGE_MESSAGE_KIND, HISTORY_PURGE_POLL_INTERVAL_MS } from '@/constants/historyPurge'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import type { IpcError, JobId, PathMatcher, PurgeManifest, PurgeReport, PurgeRequest, RefScope, SecretPattern } from '@/types/generated/bindings'
import { toIpcError } from '@/utils/ipcError'
import { issueJobId } from '@/utils/jobId'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { IPC_JOB_CANCELLED_ERROR_CODE } from '@/constants/ipcContract'

function isPurgeReport(value: unknown): value is PurgeReport {
  if (!isRecord(value)) return false
  const counts = [value.commitsScanned, value.commitsRewritten, value.commitsDropped,
    value.blobsRemoved, value.blobsRedacted, value.signaturesDropped]
  return typeof value.purgeId === 'string' && typeof value.planFingerprint === 'string'
    && counts.every(count => Number.isSafeInteger(count) && Number(count) >= 0)
    && Array.isArray(value.refsUpdated) && value.refsUpdated.every(change => isRecord(change)
      && typeof change.refName === 'string' && typeof change.oldOid === 'string'
      && typeof change.newOid === 'string' && typeof change.backupRef === 'string')
    && Array.isArray(value.remotesContaining) && value.remotesContaining.every(remote => isRecord(remote)
      && typeof remote.remote === 'string' && typeof remote.branch === 'string'
      && typeof remote.refName === 'string' && typeof remote.oldRemoteOid === 'string')
}

function isPurgeManifests(value: unknown): value is PurgeManifest[] {
  return Array.isArray(value) && value.every(item => isRecord(item) && typeof item.purgeId === 'string'
    && Array.isArray(item.refs) && isRecord(item.request)
    && typeof item.timestampUnixSeconds === 'number' && typeof item.signedCommitCount === 'number')
}

function lines(value: string): string[] {
  return value.split(/\r?\n/u).map(line => line.trim()).filter(Boolean)
}

function secretLines(value: string): string[] {
  return value.split(/\r?\n/u).filter(line => line.length > 0)
}

function pathMatcher(path: string): PathMatcher {
  const bytes = Array.from(new TextEncoder().encode(path))
  if (path.includes('*') || path.includes('?') || path.includes('[')) return { kind: 'glob', pattern: bytes }
  if (path.endsWith('/')) return { kind: 'directory', path: Array.from(new TextEncoder().encode(path.slice(0, -1))) }
  return { kind: 'exact', path: bytes }
}

export const useHistoryPurgeStore = defineStore('historyPurge', () => {
  let session = 0
  const sessionId = ref(0)
  const repoPath = ref<string | null>(null)
  const step = ref<'paths' | 'preview' | 'confirm' | 'result'>('paths')
  const pathsText = ref('')
  const exactAuditPaths = ref<string[]>([])
  const refsText = ref('')
  const allRefs = ref(true)
  const secretsText = ref('')
  const keepEmpty = ref(false)
  const addToGitignore = ref(false)
  const confirmationName = ref('')
  const finalizeConfirmed = ref(false)
  const busy = ref(false)
  const purgeJob = ref<JobId | null>(null)
  const activePurgeRepoPath = ref<string | null>(null)
  const cancelling = ref(false)
  const error = ref<IpcError | null>(null)
  const previewReport = ref<PurgeReport | null>(null)
  const report = ref<PurgeReport | null>(null)
  const unacknowledgedReports = ref(new Map<string, PurgeReport>())
  const purges = ref<PurgeManifest[]>([])
  const existing = ref<PurgeManifest | null>(null)
  const repositoryName = computed(() => repoPath.value === null ? null : repositoryPathSegment(repoPath.value))
  const canConfirm = computed(() => step.value === 'confirm' && previewReport.value !== null
    && repositoryName.value !== null && confirmationName.value === repositoryName.value)
  const validInput = computed(() => (lines(pathsText.value).length > 0 || exactAuditPaths.value.length > 0 || secretLines(secretsText.value).length > 0)
    && (allRefs.value || lines(refsText.value).length > 0))

  function publishResultWarnings(path: string): void {
    for (const [kind, text] of [['backup', HISTORY_PURGE_COPY.backup], ['force-push', HISTORY_PURGE_COPY.forcePushGuidance],
      ['finalize', HISTORY_PURGE_COPY.finalizeWarning]] as const) {
      useMessagesStore().add({ key: `history-purge:${kind}:${path}`,
        identity: { kind: 'history-purge', subject: `${path}:${kind}` },
        severity: 'warning', source: HISTORY_PURGE_COPY.title, text })
    }
  }

  function publishFailure(kind: keyof typeof HISTORY_PURGE_MESSAGE_KIND, path: string, failure: IpcError): void {
    error.value = failure
    useMessagesStore().add({ key: `history-purge:${HISTORY_PURGE_MESSAGE_KIND[kind]}:${path}`,
      severity: 'error', source: HISTORY_PURGE_COPY.title, text: failure.message })
  }

  watch([pathsText, refsText, allRefs, secretsText, keepEmpty, addToGitignore], () => {
    if (step.value === 'result') return
    previewReport.value = null
    confirmationName.value = ''
    step.value = 'paths'
  }, { flush: 'sync' })
  watch([refsText, allRefs], () => {
    exactAuditPaths.value = []
  }, { flush: 'sync' })

  function open(path: string, initialPaths: string[] = []): void {
    if (purgeJob.value !== null) {
      if (activePurgeRepoPath.value === path) repoPath.value = path
      return
    }
    if (repoPath.value === path && report.value !== null && !busy.value && initialPaths.length === 0) {
      repoPath.value = path
      return
    }
    if (initialPaths.length > 0 || (busy.value && repoPath.value === path)) unacknowledgedReports.value.delete(path)
    session += 1
    sessionId.value = session
    repoPath.value = path
    useMessagesStore().add({ key: `history-purge:rotation:${path}`, severity: 'warning',
      identity: { kind: 'history-purge', subject: `${path}:rotation` },
      source: HISTORY_PURGE_COPY.title, text: HISTORY_PURGE_COPY.rotation })
    busy.value = false
    pathsText.value = initialPaths.join('\n')
    exactAuditPaths.value = []
    refsText.value = ''
    allRefs.value = true
    secretsText.value = ''
    keepEmpty.value = false
    addToGitignore.value = false
    confirmationName.value = ''
    finalizeConfirmed.value = false
    previewReport.value = null
    report.value = unacknowledgedReports.value.get(path) ?? null
    existing.value = null
    purges.value = []
    error.value = null
    cancelling.value = false
    step.value = report.value === null ? 'paths' : 'result'
  }

  function close(): void {
    if (purgeJob.value !== null) {
      repoPath.value = null
      return
    }
    if (report.value !== null) {
      report.value = null
      step.value = 'paths'
    }
    session += 1
    sessionId.value = session
    repoPath.value = null
    busy.value = false
    secretsText.value = ''
    exactAuditPaths.value = []
    error.value = null
  }

  function openExisting(id: string): void {
    const found = purges.value.find(item => item.purgeId === id)
    if (found === undefined) return
    existing.value = found
    report.value = null
    finalizeConfirmed.value = false
    step.value = 'result'
    if (repoPath.value !== null) publishResultWarnings(repoPath.value)
  }

  function request(dryRun: boolean): PurgeRequest {
    const refs: RefScope = allRefs.value ? { kind: 'all' } : { kind: 'explicit', refs: lines(refsText.value) }
    const replaceText: SecretPattern[] = secretLines(secretsText.value).map(secret => ({ kind: 'literal', bytes: Array.from(new TextEncoder().encode(secret)) }))
    return {
      paths: [
        ...lines(pathsText.value).map(pathMatcher),
        ...exactAuditPaths.value.map(path => ({ kind: 'exact' as const, path: Array.from(new TextEncoder().encode(path)) })),
      ], refs, replaceText,
      pruneEmpty: keepEmpty.value ? 'keep' : 'drop', dryRun,
      addToGitignore: addToGitignore.value,
      expectedPlanFingerprint: null,
    }
  }

  function addAuditedPaths(paths: string[]): void {
    exactAuditPaths.value = [...new Set([...exactAuditPaths.value, ...paths])]
    previewReport.value = null
    confirmationName.value = ''
    step.value = 'paths'
  }

  function removeAuditedPath(path: string): void {
    exactAuditPaths.value = exactAuditPaths.value.filter(entry => entry !== path)
    previewReport.value = null
    confirmationName.value = ''
    step.value = 'paths'
  }

  function newJob(): Promise<JobId> {
    return issueJobId(`${HISTORY_PURGE_JOB_PREFIX}${crypto.randomUUID()}`)
  }

  async function preview(): Promise<boolean> {
    const path = repoPath.value
    if (path === null || !validInput.value || busy.value) return false
    busy.value = true
    error.value = null
    const input = request(true)
    const snapshot = JSON.stringify(input)
    const activeSession = session
    try {
      const job = await newJob()
      if (session !== activeSession || repoPath.value !== path || JSON.stringify(request(true)) !== snapshot) return false
      const result = await commands.purgeHistory(path, input, job)
      if (session !== activeSession || repoPath.value !== path || JSON.stringify(request(true)) !== snapshot) return false
      if (result.status === 'error') { publishFailure('preview', path, result.error); return false }
      if (!isPurgeReport(result.data)) {
        publishFailure('preview', path, { code: 'validation', message: HISTORY_PURGE_COPY.invalid })
        return false
      }
      previewReport.value = result.data
      step.value = 'preview'
      return true
    } catch (reason: unknown) {
      publishFailure('preview', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      return false
    } finally {
      busy.value = false
    }
  }

  function continueToConfirmation(): void {
    if (step.value === 'preview' && previewReport.value !== null) step.value = 'confirm'
  }

  async function purge(): Promise<boolean> {
    const path = repoPath.value
    const fingerprint = previewReport.value?.planFingerprint
    if (path === null || !canConfirm.value || busy.value || typeof fingerprint !== 'string') return false
    const activeSession = session
    busy.value = true
    let job: JobId
    try {
      job = await newJob()
    } catch (reason: unknown) {
      publishFailure('purge', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      busy.value = false
      return false
    }
    if (session !== activeSession || repoPath.value !== path || previewReport.value?.planFingerprint !== fingerprint) {
      busy.value = false
      return false
    }
    error.value = null
    cancelling.value = false
    purgeJob.value = job
    activePurgeRepoPath.value = path
    const backgroundTasks = useBackgroundTasksStore()
    const taskId = backgroundTasks.begin({ kind: 'history-purge', phase: 'running', job, repoPath: path,
      cancel: () => {
        void cancelPurge(taskId).then(cancelled => {
          if (!cancelled) backgroundTasks.setCancelling(taskId, false)
        })
      } })
    let pollPending = false
    const interval = setInterval(() => {
      if (pollPending) return
      pollPending = true
      void commands.getJobProgress(job).then(result => {
        if (purgeJob.value?.queryKey !== job.queryKey) return
        if (result.status === 'error') {
          if (result.error.code !== 'job_not_found' && result.error.code !== IPC_JOB_CANCELLED_ERROR_CODE) {
            error.value = result.error
            useMessagesStore().add({ key: `history-purge:progress:${job.queryKey}`, severity: 'error',
              source: HISTORY_PURGE_COPY.title, text: result.error.message })
          }
          return
        }
        backgroundTasks.report(taskId, result.data.completedUnits, result.data.totalUnits)
      }).catch((reason: unknown) => {
        if (purgeJob.value?.queryKey === job.queryKey) {
          error.value = toIpcError(reason, HISTORY_PURGE_COPY.failed)
          useMessagesStore().add({ key: `history-purge:progress:${job.queryKey}`, severity: 'error',
            source: HISTORY_PURGE_COPY.title, text: error.value.message })
        }
      }).finally(() => { pollPending = false })
    }, HISTORY_PURGE_POLL_INTERVAL_MS)
    try {
      const result = await commands.purgeHistory(path, {
        ...request(false), expectedPlanFingerprint: fingerprint,
      }, job)
      if (result.status === 'error') {
        if (result.error.code === IPC_JOB_CANCELLED_ERROR_CODE) backgroundTasks.finishClone(taskId, 'cancelled')
        else {
          publishFailure('purge', path, result.error)
          backgroundTasks.fail(taskId, result.error.message, null, false, result.error.code)
        }
        return false
      }
      if (!isPurgeReport(result.data)) {
        const failure = { code: 'validation', message: HISTORY_PURGE_COPY.invalid }
        publishFailure('purge', path, failure)
        backgroundTasks.fail(taskId, HISTORY_PURGE_COPY.invalid, null, false, failure.code)
        return false
      }
      error.value = null
      report.value = result.data
      unacknowledgedReports.value.set(path, result.data)
      step.value = 'result'
      publishResultWarnings(path)
      secretsText.value = ''
      backgroundTasks.finishClone(taskId, 'finished')
      if (!await useRepositoryStore().refreshRepository()) {
        publishFailure('refresh', path, { code: 'validation', message: HISTORY_PURGE_COPY.refreshed })
      }
      return true
    } catch (reason: unknown) {
      const failure = toIpcError(reason, HISTORY_PURGE_COPY.failed)
      publishFailure('purge', path, failure)
      backgroundTasks.fail(taskId, failure.message, null, false, failure.code)
      return false
    } finally {
      clearInterval(interval)
      purgeJob.value = null
      activePurgeRepoPath.value = null
      cancelling.value = false
      busy.value = false
    }
  }

  async function cancelPurge(taskId: BackgroundTaskId): Promise<boolean> {
    const job = purgeJob.value
    if (job === null || cancelling.value) return false
    cancelling.value = true
    try {
      const result = await commands.cancelJob({ job, reason: 'requestedByUser' })
      if (result.status === 'error') {
        const backgroundTasks = useBackgroundTasksStore()
        const task = backgroundTasks.tasks.find(candidate => candidate.id === taskId)
        if (task !== undefined) backgroundTasks.recordFailure(task, result.error.message, null, true, result.error.code)
        cancelling.value = false
        return false
      }
      return true
    } catch (reason: unknown) {
      const cancellationError = toIpcError(reason, HISTORY_PURGE_COPY.failed)
      const backgroundTasks = useBackgroundTasksStore()
      const task = backgroundTasks.tasks.find(candidate => candidate.id === taskId)
      if (task !== undefined) backgroundTasks.recordFailure(task, cancellationError.message, null, true, cancellationError.code)
      cancelling.value = false
      return false
    }
  }

  async function undo(): Promise<boolean> {
    const path = repoPath.value
    const id = report.value?.purgeId ?? existing.value?.purgeId
    if (path === null || id === undefined || busy.value) return false
    const activeSession = session
    busy.value = true
    error.value = null
    try {
      const result = await commands.undoHistoryPurge(path, id)
      if (session !== activeSession || repoPath.value !== path) return false
      if (result.status === 'error') { publishFailure('undo', path, result.error); return false }
      if (unacknowledgedReports.value.get(path)?.purgeId === id) unacknowledgedReports.value.delete(path)
      report.value = null
      existing.value = null
      close()
      await useRepositoryStore().refreshRepository()
      return true
    } catch (reason: unknown) {
      if (session !== activeSession || repoPath.value !== path) return false
      publishFailure('undo', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      return false
    } finally {
      if (session === activeSession && repoPath.value === path) busy.value = false
    }
  }

  async function finalize(): Promise<boolean> {
    const path = repoPath.value
    const id = report.value?.purgeId ?? existing.value?.purgeId
    if (path === null || id === undefined || !finalizeConfirmed.value || busy.value) return false
    const activeSession = session
    busy.value = true
    error.value = null
    try {
      const result = await commands.finalizeHistoryPurge(path, id)
      if (session !== activeSession || repoPath.value !== path) return false
      if (result.status === 'error') { publishFailure('finalize', path, result.error); return false }
      if (unacknowledgedReports.value.get(path)?.purgeId === id) unacknowledgedReports.value.delete(path)
      report.value = null
      existing.value = null
      close()
      return true
    } catch (reason: unknown) {
      if (session !== activeSession || repoPath.value !== path) return false
      publishFailure('finalize', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      return false
    } finally {
      if (session === activeSession && repoPath.value === path) busy.value = false
    }
  }

  async function list(path: string): Promise<boolean> {
    const activeSession = session
    error.value = null
    try {
      const result = await commands.listHistoryPurges(path)
      if (activeSession !== session || repoPath.value !== path) return false
      if (result.status === 'error') { publishFailure('list', path, result.error); return false }
      if (!isPurgeManifests(result.data)) {
        publishFailure('list', path, { code: 'validation', message: HISTORY_PURGE_COPY.invalid })
        return false
      }
      purges.value = result.data
      return true
    } catch (reason: unknown) {
      publishFailure('list', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      return false
    }
  }

  return { sessionId, repoPath, step, pathsText, exactAuditPaths, refsText, allRefs, secretsText, keepEmpty, addToGitignore,
    confirmationName, finalizeConfirmed, busy, purgeJob, cancelling, error, previewReport, report, purges, existing,
    repositoryName, canConfirm, validInput, open, close, request, addAuditedPaths, removeAuditedPath, preview, continueToConfirmation,
    purge, cancelPurge, undo, finalize, list, openExisting }
})
