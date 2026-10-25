import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'

import { repositoryPathSegment } from '@/composables/useRepositoryPath'
import { isRecord } from '@/composables/validation'
import { HISTORY_PURGE_COPY, HISTORY_PURGE_JOB_PREFIX, HISTORY_PURGE_MESSAGE_KIND, HISTORY_PURGE_POLL_INTERVAL_MS,
  HISTORY_SIZE_CONTROL_MAX_CODE, HISTORY_SIZE_DELETE_CODE, HISTORY_SIZE_JOB_PREFIX, HISTORY_SIZE_OID_HEX_LENGTH,
  HISTORY_SIZE_PATH_LIMIT, HISTORY_SIZE_RESULT_LIMIT, HISTORY_SIZE_SCHEMA_VERSION, HISTORY_SIZE_SNAPSHOT_HEX_LENGTH,
  HISTORY_SIZE_UNAVAILABLE_REASONS } from '@/constants/historyPurge'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import type { HistorySizeOutcome, IpcError, JobId, PathMatcher, PurgeManifest, PurgeReport, PurgeRequest, RefScope, RemoteRef, SecretPattern } from '@/types/generated/bindings'
import { isJobCancelled, isJobSuperseded, isNonFailureOperation, toIpcError } from '@/utils/ipcError'
import { issueJobId } from '@/utils/jobId'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { IPC_JOB_CANCELLED_ERROR_CODE } from '@/constants/ipcContract'
import { isSuperseded } from '@/utils/superseded'

const HEX = /^[0-9a-f]+$/u

function isHex(value: unknown, length: number): boolean {
  return typeof value === 'string' && value.length === length && HEX.test(value)
}

function isAuditPath(value: unknown): boolean {
  return typeof value === 'string' && value.length > 0 && value.length <= HISTORY_SIZE_PATH_LIMIT
    && value.trim() === value && ![...value].some(character => {
      const code = character.codePointAt(0)
      return code !== undefined && (code <= HISTORY_SIZE_CONTROL_MAX_CODE || code === HISTORY_SIZE_DELETE_CODE)
    }) && !value.includes('\\')
    && value.split('/').every(segment => segment !== '' && segment !== '.' && segment !== '..')
}

function isHistorySizeOutcome(value: unknown): value is HistorySizeOutcome {
  if (!isRecord(value)) return false
  if (value.status === 'unavailable') {
    const data = value.data
    return isRecord(data) && HISTORY_SIZE_UNAVAILABLE_REASONS.some(reason => reason === data.reason)
  }
  if (value.status !== 'ready' || !isRecord(value.data)) return false
  const report = value.data
  if (report.schemaVersion !== HISTORY_SIZE_SCHEMA_VERSION || !isHex(report.snapshot, HISTORY_SIZE_SNAPSHOT_HEX_LENGTH)
    || !Number.isSafeInteger(report.estimatedReclaimableBytes) || Number(report.estimatedReclaimableBytes) < 0
    || !Array.isArray(report.blobs) || report.blobs.length > HISTORY_SIZE_RESULT_LIMIT) return false
  return report.blobs.every(blob => isRecord(blob) && isAuditPath(blob.path)
    && isHex(blob.oid, HISTORY_SIZE_OID_HEX_LENGTH)
    && isHex(blob.firstCommit, HISTORY_SIZE_OID_HEX_LENGTH)
    && isHex(blob.lastCommit, HISTORY_SIZE_OID_HEX_LENGTH)
    && Number.isSafeInteger(blob.sizeBytes) && Number(blob.sizeBytes) >= 0
    && typeof blob.atHead === 'boolean'
    && typeof blob.retainedAtHead === 'boolean'
    && (!blob.atHead || blob.retainedAtHead))
}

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
  const previewReport = ref<PurgeReport | null>(null)
  const report = ref<PurgeReport | null>(null)
  const unacknowledgedReports = ref(new Map<string, PurgeReport>())
  const purges = ref<PurgeManifest[]>([])
  const existing = ref<PurgeManifest | null>(null)
  const pushedRefs = ref<string[]>([])
  const pushPending = ref(false)
  const sizeAudit = ref<HistorySizeOutcome | null>(null)
  const sizeAuditBusy = ref(false)
  let auditScopeVersion = 0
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
    if (isNonFailureOperation(failure)) return
    useMessagesStore().add({ key: failureKey(kind, path),
      identity: { kind: 'history-purge', subject: failureKey(kind, path) },
      failure: { kind: 'history-purge', code: failure.code, repository: path },
      severity: 'error', source: HISTORY_PURGE_COPY.title, text: failure.message })
  }

  function failureKey(kind: keyof typeof HISTORY_PURGE_MESSAGE_KIND, path: string): string {
    return `history-purge:${HISTORY_PURGE_MESSAGE_KIND[kind]}:${path}`
  }

  watch([pathsText, refsText, allRefs, secretsText, keepEmpty, addToGitignore], () => {
    if (step.value === 'result') return
    previewReport.value = null
    confirmationName.value = ''
    step.value = 'paths'
  }, { flush: 'sync' })
  watch([refsText, allRefs], () => {
    exactAuditPaths.value = []
    auditScopeVersion += 1
    if (sizeAudit.value?.status === 'ready') sizeAudit.value = null
    sizeAuditBusy.value = false
  }, { flush: 'sync' })

  async function pushRemote(remote: RemoteRef): Promise<boolean> {
    const path = repoPath.value
    if (path === null || pushPending.value || pushedRefs.value.includes(remote.refName)
      || !report.value?.remotesContaining.some(candidate => candidate.remote === remote.remote
        && candidate.branch === remote.branch && candidate.refName === remote.refName
        && candidate.oldRemoteOid === remote.oldRemoteOid)) return false
    const activeSession = session
    pushPending.value = true
    try {
      const result = await commands.pushRefspec(path, {
        remoteName: remote.remote, sourceBranch: remote.branch, destinationBranch: remote.branch,
        expectedRemoteOid: remote.oldRemoteOid,
      })
      if (session !== activeSession || repoPath.value !== path) return false
      if (result.status === 'error') {
        if (isNonFailureOperation(result.error)) return false
        useMessagesStore().add({ key: `history-purge:push:${path}:${remote.refName}`, severity: 'error',
          failure: { kind: 'history-purge', code: result.error.code, repository: path },
          source: HISTORY_PURGE_COPY.title, text: result.error.message })
        return false
      }
      pushedRefs.value = [...pushedRefs.value, remote.refName]
      useMessagesStore().dismissKey(`history-purge:push:${path}:${remote.refName}`)
      if (report.value !== null && report.value.remotesContaining.every(candidate => pushedRefs.value.includes(candidate.refName))) {
        useMessagesStore().dismissKey(`history-purge:force-push:${path}`)
      }
      return true
    } catch (reason: unknown) {
      if (session === activeSession && repoPath.value === path && !isNonFailureOperation(reason)) {
        const failure = toIpcError(reason, HISTORY_PURGE_COPY.failed)
        useMessagesStore().add({ key: `history-purge:push:${path}:${remote.refName}`, severity: 'error',
          failure: { kind: 'history-purge', code: failure.code, repository: path },
          source: HISTORY_PURGE_COPY.title, text: failure.message })
      }
      return false
    } finally {
      if (session === activeSession) pushPending.value = false
    }
  }

  async function loadSizeAudit(): Promise<void> {
    const path = repoPath.value
    if (path === null || sizeAuditBusy.value) return
    const activeSession = session
    const activeScopeVersion = auditScopeVersion
    const scope = request(true).refs
    const messageKey = `history-purge:size:${JSON.stringify([path, scope])}`
    sizeAuditBusy.value = true
    const current = () => session === activeSession && repoPath.value === path && auditScopeVersion === activeScopeVersion
    const publish = (severity: 'error' | 'warning', text: string, code?: string) => {
      useMessagesStore().add({ key: messageKey,
        identity: { kind: 'history-purge', subject: messageKey },
        failure: severity === 'error' ? { kind: 'history-purge', code, repository: path } : undefined, severity,
        source: HISTORY_PURGE_COPY.title, text })
    }
    try {
      const job = await issueJobId(`${HISTORY_SIZE_JOB_PREFIX}${crypto.randomUUID()}`)
      if (!current()) return
      const result = await commandsForOwner(useHistoryPurgeStore()).getHistorySize(path, scope, job)
      if (!current() || isSuperseded(result)) return
      if (result.status === 'error') {
        if (isNonFailureOperation(result.error)) return
        sizeAudit.value = null
        publish('error', result.error.message, result.error.code)
      } else if (isHistorySizeOutcome(result.data)) {
        sizeAudit.value = result.data
        if (result.data.status === 'unavailable') publish('warning', HISTORY_PURGE_COPY.sizeAuditUnavailable)
        else useMessagesStore().dismissKey(messageKey)
      } else {
        sizeAudit.value = null
        publish('error', HISTORY_PURGE_COPY.failed)
      }
    } catch (reason: unknown) {
      if (current() && !isNonFailureOperation(reason)) {
        sizeAudit.value = null
        const failure = toIpcError(reason, HISTORY_PURGE_COPY.failed)
        publish('error', failure.message, failure.code)
      }
    } finally {
      if (current()) sizeAuditBusy.value = false
    }
  }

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
    pushedRefs.value = []
    pushPending.value = false
    sizeAudit.value = null
    sizeAuditBusy.value = false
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
    pushedRefs.value = []
    pushPending.value = false
    sizeAudit.value = null
    sizeAuditBusy.value = false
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
      useMessagesStore().dismissKey(failureKey('preview', path))
      return true
    } catch (reason: unknown) {
      if (!isNonFailureOperation(reason)) publishFailure('preview', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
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
      if (!isNonFailureOperation(reason)) publishFailure('purge', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      busy.value = false
      return false
    }
    if (session !== activeSession || repoPath.value !== path || previewReport.value?.planFingerprint !== fingerprint) {
      busy.value = false
      return false
    }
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
    const progressFailures = new Set<string>()
    function reportProgressFailure(failure: IpcError): void {
      if (isNonFailureOperation(failure)) return
      const identity = JSON.stringify([failure.code, failure.message])
      if (progressFailures.has(identity)) return
      progressFailures.add(identity)
      useMessagesStore().add({ key: `history-purge:progress:${job.queryKey}`, severity: 'error',
        failure: { kind: 'history-purge', code: failure.code, repository: path },
        source: HISTORY_PURGE_COPY.title, text: failure.message }, { replace: true })
    }
    const interval = setInterval(() => {
      if (pollPending) return
      pollPending = true
      void commands.getJobProgress(job).then(result => {
        if (purgeJob.value?.queryKey !== job.queryKey) return
        if (result.status === 'error') {
          if (result.error.code !== 'job_not_found' && !isNonFailureOperation(result.error)) {
            reportProgressFailure(result.error)
          }
          return
        }
        progressFailures.clear()
        useMessagesStore().dismissKey(`history-purge:progress:${job.queryKey}`)
        backgroundTasks.report(taskId, result.data.completedUnits, result.data.totalUnits)
      }).catch((reason: unknown) => {
        if (purgeJob.value?.queryKey === job.queryKey && !isNonFailureOperation(reason)) {
          reportProgressFailure(toIpcError(reason, HISTORY_PURGE_COPY.failed))
        }
      }).finally(() => { pollPending = false })
    }, HISTORY_PURGE_POLL_INTERVAL_MS)
    try {
      const result = await commands.purgeHistory(path, {
        ...request(false), expectedPlanFingerprint: fingerprint,
      }, job)
      if (result.status === 'error') {
        if (result.error.code === IPC_JOB_CANCELLED_ERROR_CODE) {
          backgroundTasks.finishClone(taskId, 'cancelled')
        } else if (isJobSuperseded(result.error)) backgroundTasks.finishClone(taskId, 'cancelled')
        else {
          publishFailure('purge', path, result.error)
          backgroundTasks.fail(taskId, result.error.message, null, false, result.error.code)
        }
        return false
      }
      if (!isPurgeReport(result.data)) {
        const failure: IpcError = { code: 'validation', message: HISTORY_PURGE_COPY.invalid }
        publishFailure('purge', path, failure)
        backgroundTasks.fail(taskId, HISTORY_PURGE_COPY.invalid, null, false, failure.code)
        return false
      }
        report.value = result.data
      unacknowledgedReports.value.set(path, result.data)
      step.value = 'result'
      publishResultWarnings(path)
      secretsText.value = ''
      backgroundTasks.finishClone(taskId, 'finished')
      useMessagesStore().dismissKey(failureKey('purge', path))
      if (!await useRepositoryStore().refreshRepository()) {
        publishFailure('refresh', path, { code: 'validation', message: HISTORY_PURGE_COPY.refreshed })
      } else useMessagesStore().dismissKey(failureKey('refresh', path))
      return true
    } catch (reason: unknown) {
      if (isJobSuperseded(reason) || isJobCancelled(reason)) backgroundTasks.finishClone(taskId, 'cancelled')
      else {
        const failure = toIpcError(reason, HISTORY_PURGE_COPY.failed)
        publishFailure('purge', path, failure)
        backgroundTasks.fail(taskId, failure.message, null, false, failure.code)
      }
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
        if (isNonFailureOperation(result.error)) { cancelling.value = false; return false }
        const backgroundTasks = useBackgroundTasksStore()
        const task = backgroundTasks.tasks.find(candidate => candidate.id === taskId)
        if (task !== undefined) backgroundTasks.recordFailure(task, result.error.message, null, true, result.error.code)
        cancelling.value = false
        return false
      }
      const backgroundTasks = useBackgroundTasksStore()
      const task = backgroundTasks.tasks.find(candidate => candidate.id === taskId)
      if (task !== undefined) backgroundTasks.resolveFailure(task)
      return true
    } catch (reason: unknown) {
      if (isNonFailureOperation(reason)) { cancelling.value = false; return false }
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
    try {
      const result = await commands.undoHistoryPurge(path, id)
      if (session !== activeSession || repoPath.value !== path) return false
      if (result.status === 'error') { publishFailure('undo', path, result.error); return false }
      if (unacknowledgedReports.value.get(path)?.purgeId === id) unacknowledgedReports.value.delete(path)
      report.value = null
      existing.value = null
      useMessagesStore().dismissKey(failureKey('undo', path))
      for (const kind of ['backup', 'force-push', 'finalize'] as const) {
        useMessagesStore().dismissKey(`history-purge:${kind}:${path}`)
      }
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
    try {
      const result = await commands.finalizeHistoryPurge(path, id)
      if (session !== activeSession || repoPath.value !== path) return false
      if (result.status === 'error') { publishFailure('finalize', path, result.error); return false }
      if (unacknowledgedReports.value.get(path)?.purgeId === id) unacknowledgedReports.value.delete(path)
      report.value = null
      existing.value = null
      useMessagesStore().dismissKey(failureKey('finalize', path))
      useMessagesStore().dismissKey(`history-purge:finalize:${path}`)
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
    try {
      const result = await commands.listHistoryPurges(path)
      if (activeSession !== session || repoPath.value !== path) return false
      if (result.status === 'error') { publishFailure('list', path, result.error); return false }
      if (!isPurgeManifests(result.data)) {
        publishFailure('list', path, { code: 'validation', message: HISTORY_PURGE_COPY.invalid })
        return false
      }
      purges.value = result.data
      useMessagesStore().dismissKey(failureKey('list', path))
      return true
    } catch (reason: unknown) {
      publishFailure('list', path, toIpcError(reason, HISTORY_PURGE_COPY.failed))
      return false
    }
  }

  return { sessionId, repoPath, step, pathsText, exactAuditPaths, refsText, allRefs, secretsText, keepEmpty, addToGitignore,
    confirmationName, finalizeConfirmed, busy, purgeJob, cancelling, previewReport, report, purges, existing,
    repositoryName, canConfirm, validInput, open, close, request, addAuditedPaths, removeAuditedPath, preview, continueToConfirmation,
    purge, cancelPurge, undo, finalize, list, openExisting, pushedRefs, pushPending, sizeAudit, sizeAuditBusy,
    pushRemote, loadSizeAudit }
})
