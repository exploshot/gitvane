import { defineStore } from 'pinia'
import { markRaw } from 'vue'

import { errorMessage, ipcErrorCode, isJobSuperseded, isNonFailureOperation } from '@/utils/ipcError'
import { ephemeralJobId } from '@/utils/jobId'
import { retryAlways, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { LOCAL_AGENT_REVIEW_COPY } from '@/constants/localAgentReview'
import { getLocalAgentReviewCapability, listLocalAgentReviews, settleLocalAgentSuggestion, startLocalAgentReview } from '@/api/localAgentReview'
import type { AgentReviewUnavailable, LocalAgentReviewIdentity, LocalAgentReviewReport } from '@/api/localAgentReview'
import { useDestructiveConfirmationStore } from '@/stores/destructiveConfirmation'
import type { LocalMergeConfirmationOperation } from '@/constants/destructiveConfirmation'
import { PULL_REQUEST_ERROR_COPY, PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import { startAgentRun } from '@/api/agentRuns'
import { AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES, AGENT_AUTHOR_REVISION_PREFIX, AGENT_AUTHOR_RUN_ID_PATTERN, AGENT_RUN_COPY } from '@/constants/agentRuns'
import {
  LOCAL_PULL_REQUEST_COPY,
  LOCAL_PULL_REQUEST_ID_PREFIX,
  LOCAL_PULL_REQUEST_OPEN_JOB_PREFIX,
  LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY,
  LOCAL_REVIEW_REPLY_ID_PREFIX,
  localPullRequestLoadError,
  localMergeRefusal,
  localMergeTargetBranch,
  localPullRequestCreateRefusal,
  localPullRequestAdvanceRefusal,
  localPullRequestDiffRefusal,
  localPullRequestReadRefusal,
  localReviewThreadRefusal,
  localCheckReason,
  localCheckStatusCopy,
} from '@/constants/localPullRequests'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type {
  DiffFile,
  LocalCheckRun,
  LocalCheckVerdict,
  LocalAgentReviewListOutcome,
  LocalAgentReviewOutcome,
  LocalAgentSuggestionOutcome,
  LocalMergeRefusal,
  LocalMergeStrategy,
  LocalPullRequestRecord,
  LocalPullRequestSource,
  LocalReviewThread,
} from '@/types/generated/bindings'

const LOCAL_PULL_REQUEST_LIST_JOB_PREFIX = 'local-pull-request-list:'
const LOCAL_REVIEW_THREADS_JOB_PREFIX = 'local-review-threads:'

export interface LocalPullRequestIdentity {
  repoPath: string
  localPullRequestId: string
}

function reviewTaskKey(tabId: string, identity: LocalPullRequestIdentity): string {
  return JSON.stringify(['local', tabId, identity.repoPath, identity.localPullRequestId])
}

function createFailureSubject(repoPath: string, input: LocalPullRequestCreateInput): string {
  return JSON.stringify([repoPath, input.title, input.baseRef, input.headRef])
}

function createFailureKey(subject: string): string {
  return `${PULL_REQUEST_ERROR_TOAST_KEYS.localCreate}:${subject}`
}

function checkFailureKey(review: LocalReviewState, subject: string): string {
  return `local-review:checks:${review.identity.repoPath}:${review.identity.localPullRequestId}:${subject}`
}

function publishCheckFailure(review: LocalReviewState, subject: string, message: string, detail?: string): void {
  useMessagesStore().add({ key: checkFailureKey(review, subject),
    identity: { kind: 'message', subject: JSON.stringify(['local-check', review.identity.repoPath, review.identity.localPullRequestId, subject]) },
    severity: 'error', source: LOCAL_PULL_REQUEST_COPY.checks, text: message, detail })
}

function reviewFailureKey(tabId: string, action: 'advance' | 'merge' | 'reply' | 'resolve' | 'revision', threadId: string | null): string {
  return `local-review:${action}:${tabId}${threadId === null ? '' : `:${threadId}`}`
}

function publishReviewFailure(review: LocalReviewState, tabId: string, action: 'advance' | 'merge' | 'reply' | 'resolve' | 'revision', message: string,
  threadId: string | null = null): void {
  useMessagesStore().add({ key: reviewFailureKey(tabId, action, threadId),
    identity: { kind: 'message', subject: JSON.stringify([action, review.identity.repoPath, review.identity.localPullRequestId, threadId]) },
    severity: 'error', source: LOCAL_PULL_REQUEST_COPY.title, text: message })
}

function dismissReviewFailure(review: LocalReviewState, action: 'advance' | 'merge' | 'reply' | 'resolve' | 'revision', threadId: string | null = null): void {
  useMessagesStore().dismissIdentity({ kind: 'message', subject: JSON.stringify([action, review.identity.repoPath, review.identity.localPullRequestId, threadId]) })
}

function dismissCheckFailure(review: LocalReviewState, subject: string): void {
  useMessagesStore().dismissIdentity({ kind: 'message', subject: JSON.stringify(['local-check', review.identity.repoPath, review.identity.localPullRequestId, subject]) })
}

function publishCreateFailure(messages: ReturnType<typeof useMessagesStore>, toasts: ReturnType<typeof useToastStore>,
  subject: string, message: string): void {
  const key = createFailureKey(subject)
  messages.add({ key, identity: { kind: 'message', subject: JSON.stringify(['local-create', subject]) },
    severity: 'error', source: PULL_REQUEST_ERROR_COPY.localCreate, text: message }, { toast: false })
  toasts.show({ key, kind: 'error',
    message: PULL_REQUEST_ERROR_COPY.localCreate, details: message, journaled: true })
}

function publishCheckRunFailures(review: LocalReviewState, run: LocalCheckRun): void {
  for (const check of run.checks) {
    if (check.status.kind === 'Passed') {
      dismissCheckFailure(review, `${run.head_oid}:${check.name}`)
      continue
    }
    const detail = [localCheckReason(check.status), check.output_excerpt].filter(Boolean).join('\n')
    publishCheckFailure(review, `${run.head_oid}:${check.name}`,
      LOCAL_PULL_REQUEST_COPY.checkFailure(check.name, localCheckStatusCopy(check.status)), detail)
  }
}

function reportCachedLoadFailure(tabId: string, review: LocalReviewState, message: string, retry: () => Promise<unknown>): void {
  if (review.record === null) {
    review.error = message
    return
  }
  review.error = null
  useToastStore().show({
    key: `local-review-refresh:${reviewTaskKey(tabId, review.identity)}`,
    kind: 'error',
    message: LOCAL_PULL_REQUEST_COPY.refreshFailed,
    details: message,
    action: { label: LOCAL_PULL_REQUEST_COPY.retryReview,
      identity: `local-review-refresh:${reviewTaskKey(tabId, review.identity)}`,
      run: async () => { await retry() } },
  })
}

export interface LocalPullRequestCreateInput {
  title: string
  baseRef: string
  headRef: string
}

export interface LocalReviewState {
  identity: LocalPullRequestIdentity
  record: LocalPullRequestRecord | null
  files: DiffFile[]
  loading: boolean
  error: string | null
  section: 'files' | 'comments' | 'checks' | 'agent'
  selectedPath: string | null
  generation: number
  threads: LocalReviewThread[]
  threadsLoading: boolean
  checkRun: LocalCheckRun | null
  checkVerdict: LocalCheckVerdict | null
  checksLoading: boolean
  mergePending: boolean
  mergeRefusal: LocalMergeRefusal | null
  mergeNotice: string | null
  advancePending: boolean
  advanceNotice: string | null
}

interface LocalPullRequestsState {
  repoPath: string | null
  records: LocalPullRequestRecord[]
  loading: boolean
  loaded: boolean
  creating: boolean
  creatingGeneration: number | null
  error: string | null
  createError: string | null
  generation: number
  activeTaskId: BackgroundTaskId | null
  reviews: Record<string, LocalReviewState>
}

function branchSource(name: string): LocalPullRequestSource {
  return { kind: 'Branch', data: { name } }
}

function createId(): string {
  return `${LOCAL_PULL_REQUEST_ID_PREFIX}${crypto.randomUUID()}`
}

function warnStaleAgentSuggestions(identity: LocalPullRequestIdentity, reports: readonly LocalAgentReviewReport[], revision: string | undefined): void {
  const tasks = useBackgroundTasksStore()
  for (const report of reports) {
    for (const suggestion of report.suggestions) {
      if (suggestion.state === 'pending' && suggestion.sourceRevisionOid !== revision) {
        tasks.warn({ kind: 'component-progress', repoPath: identity.repoPath,
          subject: LOCAL_AGENT_REVIEW_COPY.tab, identityKey: suggestion.id }, LOCAL_AGENT_REVIEW_COPY.stale)
      }
    }
  }
}

export const useLocalPullRequestsStore = defineStore('localPullRequests', {
  state: (): LocalPullRequestsState => ({
    repoPath: null,
    records: [],
    loading: false,
    loaded: false,
    creating: false,
    creatingGeneration: null,
    error: null,
    createError: null,
    generation: 0,
    activeTaskId: null,
    reviews: {},
  }),
  actions: {
    async loadAgentReports(tabId: string, identity: LocalAgentReviewIdentity, revision: string | undefined, current: () => boolean,
      retry: () => void): Promise<{ capable: boolean; result: LocalAgentReviewListOutcome } | null> {
      try {
        const [capable, result] = await Promise.all([getLocalAgentReviewCapability(), listLocalAgentReviews(identity)])
        if (!current()) return null
        if (result.kind === 'unavailable') this.reportAgentUnavailable(tabId,
          { repoPath: identity.repositoryPath, localPullRequestId: identity.localPullRequestId }, 'list', result.data, retry)
        else warnStaleAgentSuggestions({ repoPath: identity.repositoryPath,
          localPullRequestId: identity.localPullRequestId }, result.data.reports, revision)
        return { capable, result }
      } catch {
        if (!current()) return null
        const reason = 'storageUnavailable'
        this.reportAgentUnavailable(tabId, { repoPath: identity.repositoryPath,
          localPullRequestId: identity.localPullRequestId }, 'list', reason, retry)
        return { capable: false, result: { kind: 'unavailable', data: reason } }
      }
    },
    async runAgentReview(tabId: string, identity: LocalAgentReviewIdentity, revision: string,
      current: () => boolean, retry: () => void): Promise<LocalAgentReviewOutcome | null> {
      try {
        await this.runChecks(tabId)
        if (!current()) return null
        const result = await startLocalAgentReview(identity, revision)
        if (!current()) return null
        if (result.kind === 'unavailable') this.reportAgentUnavailable(tabId,
          { repoPath: identity.repositoryPath, localPullRequestId: identity.localPullRequestId }, 'run', result.data, retry)
        else warnStaleAgentSuggestions({ repoPath: identity.repositoryPath,
          localPullRequestId: identity.localPullRequestId }, [result.data], revision)
        return result
      } catch (error) {
        const reason = 'runtimeUnavailable'
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: identity.repositoryPath,
          subject: LOCAL_AGENT_REVIEW_COPY.running, identityKey: JSON.stringify([identity.localPullRequestId, 'run']) },
        errorMessage(error, LOCAL_AGENT_REVIEW_COPY.unavailable[reason]), null, true, ipcErrorCode(error))
        if (!current()) return null
        return { kind: 'unavailable', data: reason }
      }
    },
    async settleAgentReviewSuggestion(tabId: string, identity: LocalAgentReviewIdentity, revision: string,
      suggestionId: string, accept: boolean, current: () => boolean, retry: () => void): Promise<LocalAgentSuggestionOutcome | null> {
      try {
        const result = await settleLocalAgentSuggestion(identity, revision, suggestionId, accept)
        if (!current()) return null
        if (result.kind === 'unavailable') this.reportAgentUnavailable(tabId,
          { repoPath: identity.repositoryPath, localPullRequestId: identity.localPullRequestId }, 'settle', result.data, retry)
        return result
      } catch {
        if (!current()) return null
        const reason = 'storageUnavailable'
        this.reportAgentUnavailable(tabId, { repoPath: identity.repositoryPath,
          localPullRequestId: identity.localPullRequestId }, 'settle', reason, retry)
        return { kind: 'unavailable', data: reason }
      }
    },
    reportAgentUnavailable(tabId: string, identity: LocalPullRequestIdentity, operation: 'list' | 'run' | 'settle',
      reason: AgentReviewUnavailable, retry: (() => void) | null): void {
      const taskIdentity = JSON.stringify([identity.localPullRequestId, operation])
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: identity.repoPath,
        subject: LOCAL_AGENT_REVIEW_COPY.running, identityKey: taskIdentity },
        LOCAL_AGENT_REVIEW_COPY.unavailable[reason], retry === null ? null : {
          available: () => this.reviews[tabId]?.identity.repoPath === identity.repoPath
            && this.reviews[tabId]?.identity.localPullRequestId === identity.localPullRequestId,
          run: retry,
        }, true)
    },
    clearRepository(): void {
      const clearedGeneration = this.generation
      ++this.generation
      if (this.creatingGeneration === clearedGeneration) {
        this.creating = false
        this.creatingGeneration = null
      }
      const tasks = useBackgroundTasksStore()
      if (this.activeTaskId !== null) tasks.abandon(this.activeTaskId)
      this.activeTaskId = null
      this.repoPath = null
      this.records = []
      this.loading = false
      this.loaded = false
      this.error = null
      this.createError = null
    },
    selectRepository(repoPath: string): void {
      if (this.repoPath === repoPath) return
      this.clearRepository()
      this.repoPath = repoPath
    },
    async load(repoPath: string): Promise<boolean> {
      this.selectRepository(repoPath)
      const generation = ++this.generation
      if (this.creatingGeneration !== null && this.creatingGeneration !== generation) {
        this.creating = false
        this.creatingGeneration = null
      }
      const tasks = useBackgroundTasksStore()
      const messages = useMessagesStore()
      if (this.activeTaskId !== null) tasks.abandon(this.activeTaskId)
      const job = await ephemeralJobId(LOCAL_PULL_REQUEST_LIST_JOB_PREFIX, [repoPath])
      const taskId = tasks.begin({ kind: 'localPullRequests', repoPath, job })
      this.activeTaskId = taskId
      const messageKey = `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:${repoPath}`
      const fail = (message: string, details: string, code?: string): void => {
        this.error = message
        tasks.fail(taskId, message, {
          available: () => this.repoPath === repoPath,
          run: () => { void this.load(repoPath) },
        }, false, code, false, messageKey)
        messages.add({ key: messageKey, identity: { kind: 'localPullRequests',
          subject: JSON.stringify([repoPath, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY]) },
          failure: { kind: 'localPullRequests', code, repository: repoPath },
          severity: 'error', source: LOCAL_PULL_REQUEST_COPY.title, text: message, detail: details, action: {
          label: LOCAL_PULL_REQUEST_COPY.refresh, identity: messageKey,
          run: async () => { await this.load(repoPath) },
        } }, { toast: false, replace: true })
      }
      this.repoPath = repoPath
      this.loading = true
      this.loaded = false
      this.error = null
      try {
        const result = await commandsForOwner(this).listLocalPullRequests({ repository_path: repoPath }, job)
        if (result.status === 'ok' && generation === this.generation && repoPath === this.repoPath
          && !isSuperseded(result)) tasks.submitted(taskId, job, () => { void this.load(repoPath) })
        if (generation !== this.generation || repoPath !== this.repoPath) {
          tasks.abandon(taskId)
          return false
        }
        if (isSuperseded(result)) { tasks.abandon(taskId); return false }
        if (result.status === 'error') {
          if (isNonFailureOperation(result.error)) { tasks.abandon(taskId); return false }
          fail(localPullRequestLoadError(result.error), result.error.message, result.error.code)
          return false
        }
        if (result.data.kind === 'Refused') {
          const details = localPullRequestReadRefusal(result.data.data.reason)
          fail(LOCAL_PULL_REQUEST_COPY.loadFailed(details), details)
          return false
        }
        this.records = markRaw(result.data.data.records)
        this.loaded = true
        tasks.resolveFailure({ kind: 'localPullRequests', repoPath, subject: null, identityKey: null })
        tasks.settle(taskId)
        messages.dismissKey(messageKey)
        return true
      } catch (reason: unknown) {
        if (generation === this.generation && repoPath === this.repoPath) {
          if (isNonFailureOperation(reason)) { tasks.abandon(taskId); return false }
          const details = errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed)
          fail(LOCAL_PULL_REQUEST_COPY.loadFailed(details), details, ipcErrorCode(reason))
        } else tasks.abandon(taskId)
        return false
      } finally {
        if (generation === this.generation && repoPath === this.repoPath) {
          this.loading = false
          this.activeTaskId = null
        }
      }
    },
    async create(repoPath: string, input: LocalPullRequestCreateInput): Promise<LocalPullRequestRecord | null> {
      if (this.creatingGeneration === this.generation) return null
      const messages = useMessagesStore()
      const toasts = useToastStore()
      const generation = this.generation
      const failureSubject = createFailureSubject(repoPath, input)
      this.creating = true
      this.creatingGeneration = generation
      this.createError = null
      try {
        const result = await commands.createLocalPullRequest({
          repository_path: repoPath,
          id: createId(),
          title: input.title,
          base: branchSource(input.baseRef),
          head: branchSource(input.headRef),
        })
        if (generation !== this.generation || this.repoPath !== repoPath) return null
        if (result.status === 'error') {
          publishCreateFailure(messages, toasts, failureSubject, result.error.message)
          return null
        }
        if (result.data.kind === 'Refused') {
          const message = localPullRequestCreateRefusal(result.data.data.reason)
          this.createError = message
          publishCreateFailure(messages, toasts, failureSubject, message)
          return null
        }
        const record = result.data.data.record
        if (this.repoPath === repoPath) this.records = markRaw([record, ...this.records])
        messages.dismissIdentity({ kind: 'message', subject: JSON.stringify(['local-create', failureSubject]) })
        return record
      } catch (reason: unknown) {
        if (generation === this.generation && this.repoPath === repoPath) {
          const message = errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed)
          publishCreateFailure(messages, toasts, failureSubject, message)
        }
        return null
      } finally {
        if (this.creatingGeneration === generation) {
          this.creating = false
          this.creatingGeneration = null
        }
      }
    },
    registerReview(tabId: string, identity: LocalPullRequestIdentity): void {
      this.reviews[tabId] = {
        identity: { ...identity },
        record: null,
        files: [],
        loading: false,
        error: null,
        section: 'files',
        selectedPath: null,
        generation: 0,
        threads: [],
        threadsLoading: false,
        checkRun: null,
        checkVerdict: null,
        checksLoading: false,
        mergePending: false,
        mergeRefusal: null,
        mergeNotice: null,
        advancePending: false,
        advanceNotice: null,
      }
    },
    closeReview(tabId: string): void {
      const review = this.reviews[tabId]
      if (review !== undefined) useBackgroundTasksStore().abandonOwner(reviewTaskKey(tabId, review.identity))
      delete this.reviews[tabId]
    },
    showSection(tabId: string, section: LocalReviewState['section']): void {
      const review = this.reviews[tabId]
      if (review === undefined) return
      review.section = section
    },
    selectFile(tabId: string, path: string | null): void {
      const review = this.reviews[tabId]
      if (review === undefined) return
      review.selectedPath = path
    },
    async loadReview(tabId: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.loading) return false
      const generation = ++review.generation
      review.loading = true
      review.error = null
      const request = {
        repository_path: review.identity.repoPath,
        id: review.identity.localPullRequestId,
      }
      const tasks = useBackgroundTasksStore()
      const identityKey = reviewTaskKey(tabId, review.identity)
      const job = await ephemeralJobId(LOCAL_PULL_REQUEST_OPEN_JOB_PREFIX, [request])
      const taskId = tasks.begin({ kind: 'pr-load', repoPath: review.identity.repoPath, job,
        subject: review.identity.localPullRequestId, identityKey })
      try {
        const opened = await commands.openLocalPullRequest(request, job)
        if (opened.status === 'ok' && this.reviews[tabId] === review && review.generation === generation) tasks.submitted(taskId, job,
          () => { void this.loadReview(tabId) })
        if (this.reviews[tabId] !== review || review.generation !== generation) return false
        if (opened.status === 'error') {
          if (isJobSuperseded(opened.error)) { tasks.abandon(taskId); return false }
          const message = opened.error.message
          reportCachedLoadFailure(tabId, review, message, () => this.loadReview(tabId))
          tasks.fail(taskId, message, retryAlways(() => { void this.loadReview(tabId) }), review.record === null)
          return false
        }
        if (opened.data.kind === 'Missing') {
          const message = LOCAL_PULL_REQUEST_COPY.missing
          reportCachedLoadFailure(tabId, review, message, () => this.loadReview(tabId))
          tasks.fail(taskId, message, retryAlways(() => { void this.loadReview(tabId) }), review.record === null)
          return false
        }
        if (opened.data.kind === 'Refused') {
          const message = localPullRequestReadRefusal(opened.data.data.reason)
          reportCachedLoadFailure(tabId, review, message, () => this.loadReview(tabId))
          tasks.fail(taskId, message, retryAlways(() => { void this.loadReview(tabId) }), review.record === null)
          return false
        }
        const record = opened.data.data.record
        const diff = await commands.readLocalPullRequestDiff({
          ...request,
          expected_revision_oid: record.revision_oid,
        })
        if (this.reviews[tabId] !== review || review.generation !== generation) return false
        if (diff.status === 'error') {
          if (isJobSuperseded(diff.error)) { tasks.abandon(taskId); return false }
          const message = diff.error.message
          reportCachedLoadFailure(tabId, review, message, () => this.loadReview(tabId))
          tasks.fail(taskId, message, retryAlways(() => { void this.loadReview(tabId) }), review.record === null)
          return false
        }
        if (diff.data.kind === 'Refused') {
          const message = localPullRequestDiffRefusal(diff.data.data.reason)
          reportCachedLoadFailure(tabId, review, message, () => this.loadReview(tabId))
          tasks.fail(taskId, message, retryAlways(() => { void this.loadReview(tabId) }), review.record === null)
          return false
        }
        review.record = markRaw(diff.data.data.diff.record)
        review.files = markRaw(diff.data.data.diff.files)
        review.threads = []
        review.threadsLoading = false
        review.checkRun = null
        review.checkVerdict = null
        review.mergeRefusal = null
        review.mergeNotice = null
        useToastStore().remove(`local-review-refresh:${reviewTaskKey(tabId, review.identity)}`)
        tasks.resolveFailure({ kind: 'pr-load', repoPath: review.identity.repoPath,
          subject: review.identity.localPullRequestId, identityKey })
        if (review.selectedPath !== null && !review.files.some((file) => file.newPath === review.selectedPath || file.oldPath === review.selectedPath)) {
          review.selectedPath = null
        }
        if (review.section === 'comments') await this.loadThreads(tabId)
        return this.reviews[tabId] === review && review.generation === generation
      } catch (reason: unknown) {
        if (this.reviews[tabId] === review && review.generation === generation) {
          if (isJobSuperseded(reason)) { tasks.abandon(taskId); return false }
          const message = errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed)
          reportCachedLoadFailure(tabId, review, message, () => this.loadReview(tabId))
          tasks.fail(taskId, message, retryAlways(() => { void this.loadReview(tabId) }), review.record === null)
        }
        return false
      } finally {
        if (this.reviews[tabId] === review && review.generation === generation) review.loading = false
        if (this.reviews[tabId] === review && review.generation === generation
          && tasks.tasks.some(task => task.id === taskId)) tasks.settle(taskId)
      }
    },
    async loadThreads(tabId: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null || review.threadsLoading) return false
      const threadsBeforeLoad = review.threads
      const revisionOid = review.record.revision_oid
      review.threadsLoading = true
      const tasks = useBackgroundTasksStore()
      const job = await ephemeralJobId(LOCAL_REVIEW_THREADS_JOB_PREFIX, [review.identity.repoPath, review.identity.localPullRequestId, revisionOid])
      const taskId = tasks.begin({ kind: 'pr-comments', repoPath: review.identity.repoPath, job,
        subject: review.identity.localPullRequestId, identityKey: reviewTaskKey(tabId, review.identity) })
      try {
        const result = await commands.listLocalReviewThreads({
          repositoryPath: review.identity.repoPath,
          localPullRequestId: review.identity.localPullRequestId,
          expectedRevisionOid: revisionOid,
        }, job)
        if (result.status === 'ok' && this.reviews[tabId] === review && review.threads === threadsBeforeLoad) tasks.submitted(taskId, job,
          () => { void this.loadThreads(tabId) })
        if (this.reviews[tabId] !== review || review.threads !== threadsBeforeLoad) return false
        if (result.status === 'error') {
          if (isJobSuperseded(result.error)) { tasks.abandon(taskId); return false }
          const message = result.error.message
          tasks.fail(taskId, message, retryAlways(() => { void this.loadThreads(tabId) }))
          return false
        }
        if (result.data.kind === 'refused') {
          const message = localReviewThreadRefusal(result.data.reason)
          tasks.fail(taskId, message, retryAlways(() => { void this.loadThreads(tabId) }))
          return false
        }
        review.threads = markRaw(result.data.result.threads)
        review.threadsLoading = false
        return true
      } catch (reason: unknown) {
        if (this.reviews[tabId] !== review || review.threads !== threadsBeforeLoad) return false
        if (isJobSuperseded(reason)) { tasks.abandon(taskId); return false }
        const message = errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed)
        tasks.fail(taskId, message, retryAlways(() => { void this.loadThreads(tabId) }))
        return false
      } finally {
        if (this.reviews[tabId] === review && review.threads === threadsBeforeLoad) review.threadsLoading = false
        if (tasks.tasks.some(task => task.id === taskId)) tasks.settle(taskId)
      }
    },
    async replyThread(tabId: string, threadId: string, body: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null || body.length === 0) return false
      try {
        const result = await commands.replyLocalReviewThread({
          repositoryPath: review.identity.repoPath,
          localPullRequestId: review.identity.localPullRequestId,
          expectedRevisionOid: review.record.revision_oid,
          threadId,
          commentId: `${LOCAL_REVIEW_REPLY_ID_PREFIX}${crypto.randomUUID()}`,
          author: { kind: 'human' },
          body,
          createdAt: Date.now(),
        })
        if (result.status === 'error') {
          publishReviewFailure(review, tabId, 'reply', result.error.message, threadId)
          return false
        }
        if (result.data.kind === 'refused') {
          publishReviewFailure(review, tabId, 'reply', localReviewThreadRefusal(result.data.reason), threadId)
          return false
        }
        this.applyThreadMutation(review, result.data.result)
        const projectionFailure = result.data.result.projectionFailure?.detail ?? null
        if (projectionFailure !== null) publishReviewFailure(review, tabId, 'reply', projectionFailure, threadId)
        else dismissReviewFailure(review, 'reply', threadId)
        return true
      } catch (reason: unknown) {
        publishReviewFailure(review, tabId, 'reply', errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed), threadId)
        return false
      }
    },
    async resolveThread(tabId: string, threadId: string, resolved: boolean): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null) return false
      try {
        const result = await commands.resolveLocalReviewThread({
          repositoryPath: review.identity.repoPath,
          localPullRequestId: review.identity.localPullRequestId,
          expectedRevisionOid: review.record.revision_oid,
          threadId,
          resolved,
        })
        if (result.status === 'error') {
          publishReviewFailure(review, tabId, 'resolve', result.error.message, threadId)
          return false
        }
        if (result.data.kind === 'refused') {
          publishReviewFailure(review, tabId, 'resolve', localReviewThreadRefusal(result.data.reason), threadId)
          return false
        }
        this.applyThreadMutation(review, result.data.result)
        const projectionFailure = result.data.result.projectionFailure?.detail ?? null
        if (projectionFailure !== null) publishReviewFailure(review, tabId, 'resolve', projectionFailure, threadId)
        else dismissReviewFailure(review, 'resolve', threadId)
        return true
      } catch (reason: unknown) {
        publishReviewFailure(review, tabId, 'resolve', errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed), threadId)
        return false
      }
    },
    async startAuthorRevision(tabId: string, threadId: string): Promise<boolean> {
      const review = this.reviews[tabId]
      const record = review?.record
      const thread = review?.threads.find(item => item.id === threadId)
      const unavailable = (): false => {
        if (review !== undefined) publishReviewFailure(review, tabId, 'revision', LOCAL_PULL_REQUEST_COPY.revisionUnavailable, threadId)
        return false
      }
      if (review === undefined || record === null || record === undefined || record.state !== 'open' || thread === undefined) return unavailable()
      const humanComments = thread.comments.filter(comment => comment.author.kind === 'human')
      if (humanComments.length === 0) return unavailable()
      const instructions = `${AGENT_RUN_COPY.authorFeedbackInstruction} ${thread.anchor.filePath}:${thread.anchor.lineStart}\n${humanComments.map(comment => comment.body).join('\n')}\n\n${AGENT_RUN_COPY.authorCommitInstruction}`
      if (new TextEncoder().encode(instructions).length > AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES) return unavailable()
      try {
        await startAgentRun({
          runId: crypto.randomUUID().replace(AGENT_AUTHOR_RUN_ID_PATTERN, ''),
          repositoryPath: review.identity.repoPath,
          kind: 'author',
          taskRef: `${AGENT_AUTHOR_REVISION_PREFIX}${record.id}:${record.revision_oid}:${record.head_oid}`,
          displayName: null,
          provider: null,
          ticketRef: null,
          requiredIsolation: 'microVm',
          input: { instructions, contextRefs: [], providerModel: null, accountPin: null },
        })
        dismissReviewFailure(review, 'revision', threadId)
        return true
      } catch (reason: unknown) {
        publishReviewFailure(review, tabId, 'revision', errorMessage(reason, LOCAL_PULL_REQUEST_COPY.revisionFailed), threadId)
        return false
      }
    },
    applyThreadMutation(
      review: LocalReviewState,
      mutation: { revisionOid: string; thread: LocalReviewThread },
    ): void {
      if (review.record === null) return
      review.record = markRaw({
        ...review.record,
        revision: review.record.revision + 1,
        revision_oid: mutation.revisionOid,
      })
      const index = review.threads.findIndex(thread => thread.id === mutation.thread.id)
      review.threads = markRaw(index < 0
        ? [...review.threads, mutation.thread]
        : review.threads.map(thread => thread.id === mutation.thread.id ? mutation.thread : thread))
    },
    async loadChecks(tabId: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null || review.checksLoading) return false
      review.checksLoading = true
      try {
        const result = await commands.getLatestLocalCheckRun({
          repository_path: review.identity.repoPath,
          id: review.identity.localPullRequestId,
          head_oid: review.record.head_oid,
        })
        if (result.status === 'error') {
          publishCheckFailure(review, 'load', result.error.message)
          return false
        }
        review.checkRun = result.data === null ? null : markRaw(result.data)
        review.checkVerdict = result.data?.verdict ?? { kind: 'NotRun' }
        dismissCheckFailure(review, 'load')
        if (result.data !== null) publishCheckRunFailures(review, result.data)
        return true
      } catch (reason: unknown) {
        publishCheckFailure(review, 'load', errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed))
        return false
      } finally {
        review.checksLoading = false
      }
    },
    async runChecks(tabId: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null || review.checksLoading) return false
      const headOid = review.record.head_oid
      review.checksLoading = true
      try {
        const result = await commands.runLocalChecks({
          repository_path: review.identity.repoPath,
          id: review.identity.localPullRequestId,
          expected_head_oid: headOid,
        })
        if (result.status === 'error') {
          publishCheckFailure(review, `${headOid}:run`, result.error.message)
          return false
        }
        if (result.data.kind === 'Refused') {
          const reason = result.data.data.reason
          const failure = reason.kind === 'VmUnavailable'
            ? LOCAL_PULL_REQUEST_COPY.checkVmUnavailable
            : reason.kind === 'GuestTaskUnsupported'
              ? LOCAL_PULL_REQUEST_COPY.checkGuestTaskUnsupported
              : JSON.stringify(reason)
          publishCheckFailure(review, `${headOid}:run`, failure)
          return false
        }
        review.checkRun = markRaw(result.data.data.run)
        review.checkVerdict = result.data.data.run.verdict
        dismissCheckFailure(review, `${headOid}:run`)
        publishCheckRunFailures(review, result.data.data.run)
        return true
      } catch (reason: unknown) {
        publishCheckFailure(review, `${headOid}:run`, errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed))
        return false
      } finally {
        review.checksLoading = false
      }
    },
    async advance(tabId: string, headRef: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null || review.advancePending || headRef.trim().length === 0) return false
      review.advancePending = true
      review.advanceNotice = null
      try {
        const result = await commands.advanceLocalPullRequest({
          repository_path: review.identity.repoPath,
          id: review.identity.localPullRequestId,
          expected_revision_oid: review.record.revision_oid,
          head: branchSource(headRef.trim()),
        })
        if (result.status === 'error') {
          publishReviewFailure(review, tabId, 'advance', result.error.message, headRef.trim())
          return false
        }
        if (result.data.kind === 'Refused') {
          publishReviewFailure(review, tabId, 'advance', localPullRequestAdvanceRefusal(result.data.data.reason), headRef.trim())
          return false
        }
        const advanced = result.data.data.record
        review.record = markRaw(advanced)
        if (this.repoPath === review.identity.repoPath) {
          this.records = markRaw(this.records.map(record => record.id === advanced.id ? advanced : record))
        }
        await this.loadReview(tabId)
        dismissReviewFailure(review, 'advance', headRef.trim())
        review.advanceNotice = LOCAL_PULL_REQUEST_COPY.advanceSucceeded
        return true
      } catch (reason: unknown) {
        publishReviewFailure(review, tabId, 'advance', errorMessage(reason, LOCAL_PULL_REQUEST_COPY.advanceFailed), headRef.trim())
        return false
      } finally {
        review.advancePending = false
      }
    },
    prepareMerge(repoPath: string, strategy: LocalMergeStrategy, targetBranch: string): LocalMergeConfirmationOperation {
      const operation: LocalMergeConfirmationOperation = { kind: 'mergeLocalPullRequest', strategy, targetBranch }
      useDestructiveConfirmationStore().warn(repoPath, operation)
      return operation
    },
    async merge(
      tabId: string,
      strategy: LocalMergeStrategy,
      targetBranch: string,
    ): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.record === null || review.mergePending) return false
      review.mergePending = true
      review.mergeRefusal = null
      review.mergeNotice = null
      try {
        const result = await commands.mergeLocalPullRequest({
          repository_path: review.identity.repoPath,
          id: review.identity.localPullRequestId,
          strategy,
          expected_head_oid: review.record.head_oid,
          expected_base_oid: review.record.base_oid,
          target_branch: localMergeTargetBranch(targetBranch),
          squash_message: strategy === 'squash' ? review.record.title : null,
        })
        if (result.status === 'error') {
          publishReviewFailure(review, tabId, 'merge', result.error.message, JSON.stringify([strategy, targetBranch]))
          return false
        }
        if (result.data.kind === 'Refused') {
          review.mergeRefusal = result.data.data.reason
          publishReviewFailure(review, tabId, 'merge', localMergeRefusal(result.data.data.reason), JSON.stringify([strategy, targetBranch]))
          return false
        }
        const closed: LocalPullRequestRecord = { ...review.record, state: 'closed' }
        review.record = markRaw(closed)
        dismissReviewFailure(review, 'merge', JSON.stringify([strategy, targetBranch]))
        review.mergeNotice = LOCAL_PULL_REQUEST_COPY.mergeSucceeded
        return true
      } catch (reason: unknown) {
        publishReviewFailure(review, tabId, 'merge', errorMessage(reason, LOCAL_PULL_REQUEST_COPY.operationFailed), JSON.stringify([strategy, targetBranch]))
        return false
      } finally {
        review.mergePending = false
      }
    },
  },
})
