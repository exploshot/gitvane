import { isCredentialPending } from '@/utils/transientErrors'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { defineStore } from 'pinia'
import { markRaw, watch } from 'vue'
import { PROVIDER_COPY, PROVIDER_FAILURE_CHECK_OUTCOMES, PROVIDER_JOB_LOG_UNAVAILABLE_CODE, PROVIDER_PAGE_LIMIT } from '@/constants/providers'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { GITHUB_CHANGED_FILES_LIMIT, GITHUB_CHANGED_FILES_PAGE_LIMIT, GITHUB_CHANGED_FILES_PAGE_SIZE, GITHUB_CHANGED_FILES_PAGE_CONCURRENCY, REVIEW_RATE_LIMIT_PATTERN, REVIEW_RATE_LIMIT_RETRY_PATTERN, REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { providerReviewTaskKey, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { useProvidersStore } from '@/stores/providers'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { DiffFileSummary, ProviderAccountView, ProviderChangedFile, ProviderCheck, ProviderCheckDiagnostic, ProviderJobLog, ProviderRepository, ProviderReviewAction, ProviderReviewDetail, ProviderReviewDiagnosticKind, ProviderReviewReceipt, ProviderReviewSection, WorkspaceReview } from '@/types/generated/bindings'
import { diffFilePath } from '@/composables/useDiffStats'

import { errorMessage, ipcErrorCode, isJobCancelled, isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import { REVIEW_REPOSITORY_LINK_COPY, REVIEW_REPOSITORY_NOT_FOUND } from '@/constants/reviewRepository'

export type ReviewTabSection = 'files' | 'comments' | 'checks' | 'constellation'

interface LinkedFilesRecovery { recovered: boolean; published: boolean; interrupted?: boolean }
const INCOMPLETE_LINKED_FILES: LinkedFilesRecovery = { recovered: false, published: false }
const FAILED_LINKED_FILES: LinkedFilesRecovery = { recovered: false, published: true }
const RECOVERED_LINKED_FILES: LinkedFilesRecovery = { recovered: true, published: false }
const INTERRUPTED_LINKED_FILES: LinkedFilesRecovery = { recovered: false, published: false, interrupted: true }
const CHECK_ENRICHMENT_OPERATION = 'workflow-run'

function githubFileWindowCursors(cursor: string, count: number): string[] | null {
  try {
    const first = new URL(cursor)
    const page = Number(first.searchParams.get('page'))
    if (!Number.isSafeInteger(page) || page < 1 || page + count - 1 > GITHUB_CHANGED_FILES_PAGE_LIMIT) return null
    return Array.from({ length: count }, (_, offset) => {
      const next = new URL(cursor)
      next.searchParams.set('page', String(page + offset))
      return next.toString()
    })
  } catch {
    return null
  }
}

function providerCheckSubject(context: WorkspaceReview, headOid: string, check: ProviderCheck): string {
  return JSON.stringify([reviewScope(context), headOid, check.headOid, check.id])
}

function publishProviderCheckFailures(context: WorkspaceReview, headOid: string,
  checks: readonly ProviderCheck[], completeChecks: readonly ProviderCheck[] | null): void {
  const messages = useMessagesStore()
  for (const check of checks) {
    const outcome = check.conclusion ?? check.status
    const subject = providerCheckSubject(context, headOid, check)
    const key = `provider-check:${subject}`
    if (!PROVIDER_FAILURE_CHECK_OUTCOMES.has(outcome)) {
      messages.dismissKey(key)
      continue
    }
    messages.add({ key, identity: { kind: 'provider-check', subject },
      severity: 'error', source: PROVIDER_COPY.checks, text: PROVIDER_COPY.checkFailure(check.name, outcome),
      action: { label: REVIEW_TAB_COPY.retry, identity: key,
        disabled: () => currentReviewTab(context)?.record.detail?.request.headOid !== headOid,
        run: async () => {
          const tab = currentReviewTab(context)
          if (tab?.record.detail?.request.headOid === headOid) await useReviewTabsStore().retryProviderCheck(tab.id, headOid, subject)
        } } })
  }
  if (completeChecks !== null) {
    const prefix = reviewFailurePrefix('provider-check', context, headOid)
    const reported = new Set(completeChecks.map(check => `provider-check:${providerCheckSubject(context, headOid, check)}`))
    for (const item of [...messages.items]) {
      if (item.key.startsWith(prefix) && !reported.has(item.key)) messages.dismiss(item.id)
    }
  }
}

function reviewScope(context: WorkspaceReview): string {
  return JSON.stringify([context.connectionId, context.remoteId, context.fullPath, context.number])
}

function reviewAccountFailureKey(context: WorkspaceReview): string {
  return `provider-review-account:${reviewScope(context)}`
}

function reviewRepositoryFailureKey(context: WorkspaceReview, operation: 'picker' | 'link', path?: string): string {
  return JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey, reviewScope(context), operation, path ?? null])
}

function retryRepositorySelection(context: WorkspaceReview) {
  return { label: REVIEW_TAB_COPY.retry, identity: reviewRepositoryFailureKey(context, 'picker'),
    disabled: () => currentReviewTab(context) === null,
    run: async () => {
      const tab = currentReviewTab(context)
      if (tab === null) return
      const selected = await useReviewTabsStore().pickRepositoryForReview(tab.id).catch(() => null)
      if (selected?.status !== 'ok' || selected.data?.kind !== 'local' || selected.data.path.length === 0) return
      const current = currentReviewTab(context)
      if (current !== null) {
        try { await useReviewTabsStore().linkReviewRepository(current.id, selected.data.path,
          context.connectionId, context.remoteId) }
        catch { return }
      }
    } }
}

function retryRepositoryLink(context: WorkspaceReview, path: string) {
  return { label: REVIEW_TAB_COPY.retry, identity: reviewRepositoryFailureKey(context, 'link', path),
    disabled: () => currentReviewTab(context) === null,
    run: async () => {
      const tab = currentReviewTab(context)
      if (tab !== null) {
        try { await useReviewTabsStore().linkReviewRepository(tab.id, path,
          context.connectionId, context.remoteId) }
        catch { return }
      }
    } }
}

function reviewPageFailureKey(context: WorkspaceReview, headOid: string, section: ProviderReviewSection, cursor: string): string {
  return `provider-review-page:${JSON.stringify([reviewScope(context), headOid, section, cursor])}`
}

function githubFilesPageLimit(context: WorkspaceReview, section: ProviderReviewSection): boolean {
  return section === 'files' && useProvidersStore().accounts.find(account => account.connectionId === context.connectionId)?.kind === 'gitHub'
}

function filesPageHardLimit(record: ReviewTabState, section: ProviderReviewSection, pageCount: number): boolean {
  if (section !== 'files' || pageCount < GITHUB_CHANGED_FILES_PAGE_LIMIT) return false
  const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === record.context.connectionId)
  return (account?.kind ?? record.providerKind) !== 'gitLab'
}

function reviewPageLimit(context: WorkspaceReview, section: ProviderReviewSection): number {
  return githubFilesPageLimit(context, section) ? GITHUB_CHANGED_FILES_PAGE_LIMIT : PROVIDER_PAGE_LIMIT
}

function reviewFailurePrefix(kind: string, context: WorkspaceReview, headOid: string): string {
  return `${kind}:${JSON.stringify([reviewScope(context), headOid]).slice(0, -1)},`
}

function providerReviewLink(context: WorkspaceReview, value: string): string | null {
  const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === context.connectionId)
  if (account === undefined) return null
  try {
    const url = new URL(value)
    const origin = new URL(account.webOrigin)
    return url.protocol === 'https:' && url.origin === origin.origin ? url.toString() : null
  } catch {
    return null
  }
}

function currentReviewTab(context: WorkspaceReview): { id: string; record: ReviewTabState } | null {
  for (const [id, record] of Object.entries(useReviewTabsStore().records)) {
    if (reviewScope(record.context) === reviewScope(context)) return { id, record }
  }
  return null
}

function retryableReviewPage(context: WorkspaceReview, headOid: string): { id: string; record: ReviewTabState } | null {
  const tab = currentReviewTab(context)
  if (tab === null || tab.record.detail?.request.headOid !== headOid) return null
  return tab
}

function retryableLimitedPage(context: WorkspaceReview, headOid: string, section: ProviderReviewSection,
  cursor: string, pageCount: number): { id: string; record: ReviewTabState } | null {
  const tab = retryableReviewPage(context, headOid)
  if (tab === null || tab.record.detail?.[section].nextCursor !== cursor || tab.record.submitting
    || tab.record.pageCounts[section] !== pageCount || filesPageHardLimit(tab.record, section, pageCount)
    || tab.record.busy && section !== 'files' || section === 'files' && tab.record.filesPaging) return null
  return tab
}

function checkEnrichmentKeyPrefix(context: WorkspaceReview, headOid: string): string {
  return `provider-check-enrichment:${JSON.stringify([reviewScope(context), headOid, CHECK_ENRICHMENT_OPERATION])}:`
}

function checkEnrichmentFailureKey(context: WorkspaceReview, headOid: string, runId: string): string {
  return `${checkEnrichmentKeyPrefix(context, headOid)}${JSON.stringify(runId)}`
}

function retireUnreportedCheckEnrichmentFailures(context: WorkspaceReview, headOid: string,
  diagnostics: readonly ProviderCheckDiagnostic[]): void {
  const prefix = checkEnrichmentKeyPrefix(context, headOid)
  const reported = new Set(diagnostics.map(diagnostic => checkEnrichmentFailureKey(context, headOid, diagnostic.runId)))
  const messages = useMessagesStore()
  for (const item of [...messages.items]) {
    if (item.key.startsWith(prefix) && !reported.has(item.key)) messages.dismiss(item.id)
  }
}

function publishCheckEnrichmentDiagnostics(context: WorkspaceReview, headOid: string,
  diagnostics: readonly ProviderCheckDiagnostic[]): void {
  const messages = useMessagesStore()
  for (const diagnostic of diagnostics) {
    const key = checkEnrichmentFailureKey(context, headOid, diagnostic.runId)
    const available = () => currentReviewTab(context)?.record.detail?.request.headOid === headOid
      && useMessagesStore().items.some(item => item.key === key)
    messages.add({ key,
      identity: { kind: 'pr-checks', subject: key },
      severity: 'error', source: PROVIDER_COPY.checks, text: diagnostic.message,
      action: { label: BACKGROUND_TASK_COPY.retry, identity: key, disabled: () => !available(),
        run: async () => {
          const tab = currentReviewTab(context)
          if (available() && tab !== null) await useReviewTabsStore().retryCheckEnrichment(tab.id, headOid)
        } } }, { replace: true })
  }
}

function jobLogRevisionPrefix(review: WorkspaceReview, baseOid: string | null, headOid: string | null): string {
  return `provider-job-log:${JSON.stringify([
    review.connectionId, review.remoteId, review.fullPath, review.number,
    baseOid, headOid,
  ])}:`
}

function jobLogScopePrefix(record: ReviewTabState): string {
  return jobLogRevisionPrefix(record.context, record.detail?.request.baseOid ?? null, record.detail?.request.headOid ?? null)
}

function jobLogFailureKey(record: ReviewTabState, checkId: string, jobId: string): string {
  return `${jobLogScopePrefix(record)}${JSON.stringify([checkId, jobId])}`
}

function retryableJobLog(record: ReviewTabState, checkId: string, jobId: string,
  failureKey: string): { id: string; record: ReviewTabState } | null {
  const tab = currentReviewTab(record.context)
  return tab !== null && jobLogFailureKey(tab.record, checkId, jobId) === failureKey ? tab : null
}

function publishJobLogFailure(record: ReviewTabState, checkId: string, jobId: string,
  failureKey: string, message: string, code: string): void {
  useMessagesStore().add({ key: failureKey,
    identity: { kind: 'component-progress', subject: JSON.stringify([null, PROVIDER_COPY.jobLogLoading, failureKey]) },
    severity: 'error', source: PROVIDER_COPY.jobLogLoading, text: message,
    failure: { kind: 'provider-job-log', code }, action: {
      label: BACKGROUND_TASK_COPY.retry,
      identity: failureKey,
      disabled: () => retryableJobLog(record, checkId, jobId, failureKey) === null,
      run: async () => {
        const tab = retryableJobLog(record, checkId, jobId, failureKey)
        if (tab !== null) await useReviewTabsStore().openJobLog(tab.id, checkId, jobId, true)
      },
    } }, { toast: false, exhaustedTransient: true })
}

function linkedFilesFailurePrefix(context: WorkspaceReview, baseOid: string | null, headOid: string): string {
  return `provider-linked-files:${JSON.stringify([reviewScope(context), baseOid, headOid]).slice(0, -1)},`
}

function reviewRevisionFailurePrefixes(context: WorkspaceReview, baseOid: string | null, headOid: string | null): string[] {
  const jobLogPrefix = jobLogRevisionPrefix(context, baseOid, headOid)
  return headOid === null ? [jobLogPrefix] : [jobLogPrefix,
    reviewFailurePrefix('provider-check', context, headOid),
    checkEnrichmentKeyPrefix(context, headOid),
    reviewFailurePrefix('provider-review-page', context, headOid),
    linkedFilesFailurePrefix(context, baseOid, headOid)]
}

function hasReviewRevisionFailures(context: WorkspaceReview, baseOid: string | null, headOid: string,
  filesIdentityKey: string): boolean {
  const prefixes = reviewRevisionFailurePrefixes(context, baseOid, headOid)
  if (useMessagesStore().items.some(item => prefixes.some(prefix => item.key.startsWith(prefix)))) return true
  return useBackgroundTasksStore().failures.some(failure => {
    const identityKey = failure.identityKey
    return identityKey !== null && (prefixes.some(prefix => identityKey.startsWith(prefix))
      || failure.kind === 'pr-files' && identityKey === filesIdentityKey)
  })
}

function retireReviewRevisionFailures(context: WorkspaceReview, baseOid: string | null, headOid: string | null,
  filesIdentityKey: string | null): void {
  const prefixes = reviewRevisionFailurePrefixes(context, baseOid, headOid)
  const messages = useMessagesStore()
  for (const item of [...messages.items]) {
    if (prefixes.some(prefix => item.key.startsWith(prefix))) messages.dismiss(item.id)
  }
  const tasks = useBackgroundTasksStore()
  for (const failure of [...tasks.failures]) {
    const identityKey = failure.identityKey
    if (identityKey !== null && (prefixes.some(prefix => identityKey.startsWith(prefix))
      || failure.kind === 'pr-files' && identityKey === filesIdentityKey)) tasks.dismiss(failure.id)
  }
}

async function readJobLog(request: Parameters<typeof commands.getProviderJobLog>[0], current: () => boolean,
  cancelled: () => boolean): Promise<Awaited<ReturnType<typeof commands.getProviderJobLog>> | null> {
  const result = await retryTransientRead(() => commands.getProviderJobLog(request),
    { wait: () => current() && !cancelled() })
  return current() ? result : null
}

function linkedFilesFailureKey(context: WorkspaceReview, detail: ProviderReviewDetail, operation: string): string {
  return `provider-linked-files:${JSON.stringify([reviewScope(context), detail.request.baseOid, detail.request.headOid, operation])}`
}

function publishLinkedFilesFailure(context: WorkspaceReview, detail: ProviderReviewDetail, operation: string,
  reason: unknown): LinkedFilesRecovery {
  if (isNonFailureOperation(reason)) return INTERRUPTED_LINKED_FILES
  const failureKey = linkedFilesFailureKey(context, detail, operation)
  const available = () => {
    const current = currentReviewTab(context)?.record.detail
    return current?.request.baseOid === detail.request.baseOid
      && current.request.headOid === detail.request.headOid
      && useMessagesStore().items.some(item => item.key === failureKey)
  }
  useMessagesStore().add({ key: failureKey,
    severity: 'error', source: REVIEW_TAB_COPY.refreshFailed, text: errorMessage(reason, REVIEW_TAB_COPY.refreshFailed),
    action: { label: BACKGROUND_TASK_COPY.retry, identity: failureKey,
      disabled: () => !available(), run: async () => {
      const tab = currentReviewTab(context)
      if (available() && tab !== null) await useReviewTabsStore().loadFilesFromLinkedRepository(tab.id, tab.record, tab.record.generation)
    } } })
  return FAILED_LINKED_FILES
}

export interface ReviewDraft { body: string; action: ProviderReviewAction; revision: number }
export interface ReviewJobLogState { checkId: string | null; log: ProviderJobLog | null; loading: boolean; error: string | null }
export interface ReviewTabState {
  context: WorkspaceReview
  identityKey: string | null
  providerKind: ProviderAccountView['kind'] | null
  detail: ProviderReviewDetail | null
  busy: boolean
  submitting: boolean
  error: string | null
  unavailable: { kind: 'rateLimited'; retryAt: number | null } | { kind: 'error' } | { kind: 'credentialPending' } | null
  generation: number
  pageCounts: Record<ProviderReviewSection, number>
  drafts: Record<string, ReviewDraft>
  unavailableJobLogs: Record<string, true>
  receipt: ProviderReviewReceipt | null
  section: ReviewTabSection
  selectedPath: string | null
  filesPageError: string | null
  filesTruncated: number
  filesAutoPaging: boolean
  filesPaging: boolean
  filesPagingGeneration: number | null
  filesTaskId: BackgroundTaskId | null
  loadTaskId: BackgroundTaskId | null
  credentialApprovalTaskId: BackgroundTaskId | null
  linkedRepositoryPath: string | null
  linkedMergeBaseOid: string | null
  linkedMergeBaseKey: string | null
}
function unavailableState(message: string): ReviewTabState['unavailable'] {
  if (!REVIEW_RATE_LIMIT_PATTERN.test(message)) return { kind: 'error' }
  const retry = REVIEW_RATE_LIMIT_RETRY_PATTERN.exec(message)
  return { kind: 'rateLimited', retryAt: retry === null ? null : Date.now() + Number(retry[1]) * MILLISECONDS_PER_SECOND }
}
function retryAvailable(record: ReviewTabState): boolean {
  return record.unavailable?.kind !== 'rateLimited'
    || record.unavailable.retryAt !== null && Date.now() >= record.unavailable.retryAt
}
function repository(context: WorkspaceReview): ProviderRepository {
  return { connectionId: context.connectionId, remoteId: context.remoteId, fullPath: context.fullPath, webUrl: '', canWrite: false }
}
function taskSubject(context: WorkspaceReview): string {
  return `${context.fullPath}#${context.number}`
}
function taskIdentity(context: WorkspaceReview): string {
  const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === context.connectionId) ?? null
  return providerReviewTaskKey(context, account)
}
function filesTaskIdentity(record: ReviewTabState, detail: ProviderReviewDetail): string {
  return JSON.stringify([record.identityKey ?? taskIdentity(record.context), detail.request.baseOid, detail.request.headOid])
}
function mergeBaseKey(detail: ProviderReviewDetail): string {
  return JSON.stringify([detail.request.targetBranch, detail.request.baseOid, detail.request.headOid])
}
function providerFilesFromDiff(files: readonly DiffFileSummary[]): ProviderChangedFile[] {
  const result: ProviderChangedFile[] = []
  for (const file of files) {
    const path = diffFilePath(file)
    if (path === null) continue
    result.push({ path,
      previousPath: file.oldPath !== null && file.newPath !== null && file.oldPath !== file.newPath ? file.oldPath : null,
      kind: file.status, additions: null, deletions: null, binary: null, patch: null })
  }
  return result
}
function diagnosticTaskKind(kind: ProviderReviewDiagnosticKind): 'pr-files' | 'pr-comments' | 'pr-checks' | 'pr-approvals' | 'pr-load' {
  if (kind === 'files') return 'pr-files'
  if (kind === 'comments') return 'pr-comments'
  if (kind === 'checks' || kind === 'statuses') return 'pr-checks'
  if (kind === 'approvals') return 'pr-approvals'
  return 'pr-load'
}

const PR_LOAD_TASK_KINDS = ['pr-load', 'pr-files', 'pr-comments', 'pr-checks', 'pr-approvals'] as const satisfies readonly BackgroundTaskKind[]

function reviewRetry(context: WorkspaceReview, operation: 'load' | 'sync'): {
  available: () => boolean; run: () => Promise<boolean>
} {
  const available = () => {
    const tab = currentReviewTab(context)
    return tab !== null && retryAvailable(tab.record)
  }
  return { available, run: async () => {
    const tab = currentReviewTab(context)
    if (tab === null || !retryAvailable(tab.record)) return false
    return operation === 'sync' ? useReviewTabsStore().sync(tab.id) : useReviewTabsStore().load(tab.id)
  } }
}

function reportCachedLoadFailure(record: ReviewTabState, message: string, operation: 'load' | 'sync', suppressMessage = false): void {
  record.unavailable = unavailableState(message)
  if (record.detail === null) {
    record.error = message
    return
  }
  record.error = null
  if (suppressMessage) return
  const retry = reviewRetry(record.context, operation)
  const key = `provider-review-refresh:${record.identityKey ?? taskIdentity(record.context)}`
  useToastStore().show({
    key,
    kind: 'error',
    message: REVIEW_TAB_COPY.refreshFailed,
    details: message,
    action: { label: REVIEW_TAB_COPY.retry,
      identity: JSON.stringify([key, operation]),
      disabled: () => !retry.available(), run: retry.run },
  })
}

function publishMissingAccountFailure(context: WorkspaceReview, message: string): void {
  const key = reviewAccountFailureKey(context)
  useMessagesStore().add({ key, severity: 'error', source: PROVIDER_COPY.unavailableAccount, text: message,
    action: { label: REVIEW_TAB_COPY.retry, identity: key,
      disabled: () => {
        const tab = currentReviewTab(context)
        return tab === null || !retryAvailable(tab.record)
      },
      run: async () => {
        const tab = currentReviewTab(context)
        if (tab !== null && retryAvailable(tab.record)) await useReviewTabsStore().load(tab.id)
      } } }, { toast: false })
}

function queueReviewCredentialApproval(record: ReviewTabState): void {
  const providers = useProvidersStore()
  if (providers.accountLoadPendingTask !== null
    || providers.pendingCredentialTasks[record.context.connectionId] !== undefined) return
  const tasks = useBackgroundTasksStore()
  const id = tasks.begin({ kind: 'credential-approval', phase: 'queued',
    identityKey: reviewScope(record.context) })
  record.credentialApprovalTaskId = id
  tasks.reveal(id)
}

function reportCachedOperationFailure(record: ReviewTabState, message: string, operation: string,
  retry?: () => Promise<unknown>): void {
  if (record.detail === null) {
    record.error = message
    return
  }
  record.error = null
  useToastStore().show({
    key: `provider-review-operation:${record.identityKey ?? taskIdentity(record.context)}:${operation}`,
    kind: 'error',
    message: PROVIDER_COPY.operationFailed,
    details: message,
    action: retry === undefined ? undefined : { label: REVIEW_TAB_COPY.retry,
      identity: `provider-review-operation:${record.identityKey ?? taskIdentity(record.context)}:${operation}`,
      disabled: () => currentReviewTab(record.context) === null, run: async () => { await retry() } },
  })
}
export const useReviewTabsStore = defineStore('reviewTabs', {
  state: () => ({ records: {} as Record<string, ReviewTabState>, jobLogs: {} as Record<string, ReviewJobLogState>,
    closedRevisions: {} as Record<string, { baseOid: string | null; headOid: string; filesIdentityKey: string }>, sequence: 0 }),
  actions: {
    async resolveCouplingRepositoryPath(connectionId: string, remoteId: string, current: () => boolean): Promise<string | null> {
      const start = { kind: 'component-progress' as const, subject: REVIEW_REPOSITORY_LINK_COPY.resolveFailed,
        identityKey: JSON.stringify([connectionId, remoteId]) }
      try {
        const result = await commands.resolveReviewTabRepository(connectionId, remoteId)
        if (!current()) return null
        if (result.status === 'ok') {
          useBackgroundTasksStore().resolveFailure({ ...start, repoPath: null })
          return result.data.repoPath
        }
        if (result.error.code !== REVIEW_REPOSITORY_NOT_FOUND) useBackgroundTasksStore().recordFailure(start,
          REVIEW_REPOSITORY_LINK_COPY.resolveFailed, null, true, result.error.code)
      } catch {
        if (current()) useBackgroundTasksStore().recordFailure(start, REVIEW_REPOSITORY_LINK_COPY.resolveFailed, null, true)
      }
      return null
    },
    async pickRepositoryForReview(tabId: string) {
      const context = this.records[tabId]?.context
      if (context === undefined) throw new Error(REVIEW_TAB_COPY.unavailable)
      const key = reviewRepositoryFailureKey(context, 'picker')
      const action = retryRepositorySelection(context)
      try {
        const selected = await commands.openRepository()
        if (selected.status === 'error') {
          if (!isNonFailureOperation(selected.error)) useMessagesStore().add({ key,
            failure: { kind: 'review-repository-link', code: selected.error.code },
            severity: 'error', source: REVIEW_REPOSITORY_LINK_COPY.failed, text: REVIEW_REPOSITORY_LINK_COPY.pickerFailed, action })
        }
        else if (selected.data !== null && (selected.data.kind !== 'local' || selected.data.path.length === 0)) {
          useMessagesStore().add({ key,
            failure: { kind: 'review-repository-link' },
            severity: 'error', source: REVIEW_REPOSITORY_LINK_COPY.failed, text: REVIEW_REPOSITORY_LINK_COPY.invalidSelection, action })
        } else if (selected.status === 'ok' && selected.data !== null) useMessagesStore().dismissKey(key)
        return selected
      } catch (reason: unknown) {
        if (!isNonFailureOperation(reason)) useMessagesStore().add({ key,
          failure: { kind: 'review-repository-link' },
          severity: 'error', source: REVIEW_REPOSITORY_LINK_COPY.failed, text: REVIEW_REPOSITORY_LINK_COPY.pickerFailed, action })
        throw reason
      }
    },
    async linkReviewRepository(tabId: string, path: string, connectionId: string, remoteId: string) {
      const context = this.records[tabId]?.context
      if (context === undefined) throw new Error(REVIEW_TAB_COPY.unavailable)
      const key = reviewRepositoryFailureKey(context, 'link', path)
      const action = retryRepositoryLink(context, path)
      try {
        const linked = await commands.linkReviewTabRepository(path, connectionId, remoteId)
        if (linked.status === 'error' && !isNonFailureOperation(linked.error)) useMessagesStore().add({ key,
          failure: { kind: 'review-repository-link', code: linked.error.code },
          severity: linked.error.code === REVIEW_REPOSITORY_NOT_FOUND ? 'warning' : 'error',
          source: REVIEW_REPOSITORY_LINK_COPY.failed,
          text: linked.error.code === REVIEW_REPOSITORY_NOT_FOUND
            ? REVIEW_REPOSITORY_LINK_COPY.noMatch : REVIEW_REPOSITORY_LINK_COPY.failed, action })
        else if (linked.status === 'ok') useMessagesStore().dismissKey(key)
        return linked
      } catch (reason: unknown) {
        if (!isNonFailureOperation(reason)) useMessagesStore().add({ key,
          failure: { kind: 'review-repository-link' },
          severity: 'error', source: REVIEW_REPOSITORY_LINK_COPY.failed, text: REVIEW_REPOSITORY_LINK_COPY.failed, action })
        throw reason
      }
    },
    getLinkedRepositoryDiff(repoPath: string, mergeBaseOid: string, headOid: string, path: string) {
      return commandsForOwner(this).getDiffFile(repoPath, { kind: 'treeToTree', oldSha: mergeBaseOid, newSha: headOid }, path, null)
    },
    getReviewImageDiff(review: WorkspaceReview, baseOid: string | null, headOid: string, path: string, previousPath: string | null) {
      return commandsForOwner(this).getReviewImageDiff(review, baseOid, headOid, path, previousPath)
    },
    register(id: string, context: WorkspaceReview): void {
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === context.connectionId) ?? null
      this.records[id] = { context: { ...context }, identityKey: account === null ? null : providerReviewTaskKey(context, account),
        providerKind: account?.kind ?? null,
        detail: null, busy: false, submitting: false, error: null, unavailable: null,
        generation: ++this.sequence, pageCounts: { files: 0, comments: 0, checks: 0, statuses: 0 }, drafts: {}, unavailableJobLogs: {}, receipt: null, section: 'files', selectedPath: null,
        filesPageError: null, filesTruncated: 0, filesAutoPaging: false, filesPaging: false, filesPagingGeneration: null, filesTaskId: null, loadTaskId: null,
        credentialApprovalTaskId: null,
        linkedRepositoryPath: null, linkedMergeBaseOid: null, linkedMergeBaseKey: null }
    },
    invalidateTasks(record: ReviewTabState, kinds?: readonly BackgroundTaskKind[]): void {
      const tasks = useBackgroundTasksStore()
      if (record.identityKey !== null) tasks.abandonOwner(record.identityKey, kinds)
      if (record.filesTaskId !== null) tasks.abandon(record.filesTaskId)
      if (record.credentialApprovalTaskId !== null) tasks.abandon(record.credentialApprovalTaskId)
      record.filesTaskId = null
      record.loadTaskId = null
      record.credentialApprovalTaskId = null
      record.filesAutoPaging = false
      record.filesPaging = false
      record.filesPagingGeneration = null
    },
    close(id: string): void {
      const record = this.records[id]
      if (record === undefined) return
      this.invalidateTasks(record, PR_LOAD_TASK_KINDS)
      useReviewAnalysisStore().closeReview(record.context)
      if (record.detail !== null) {
        const prefix = reviewFailurePrefix('provider-review-page', record.context, record.detail.request.headOid)
        const messages = useMessagesStore()
        for (const item of messages.items) {
          if (item.key.startsWith(prefix) && item.action?.label === REVIEW_TAB_COPY.retry) {
            messages.retireAction(item.id, item.action)
          }
        }
      }
      const scope = reviewScope(record.context)
      const revision = record.detail !== null ? {
        baseOid: record.detail.request.baseOid, headOid: record.detail.request.headOid,
        filesIdentityKey: filesTaskIdentity(record, record.detail),
      } : this.closedRevisions[scope]
      if (revision !== undefined && hasReviewRevisionFailures(record.context, revision.baseOid,
        revision.headOid, revision.filesIdentityKey)) this.closedRevisions[scope] = revision
      else delete this.closedRevisions[scope]
      delete this.records[id]
      delete this.jobLogs[id]
    },
    closeJobLog(id: string): void {
      delete this.jobLogs[id]
    },
    async openJobLog(id: string, checkId: string, jobId: string, force = false): Promise<void> {
      const record = this.records[id]
      if (record === undefined || record.unavailableJobLogs[jobId] && !force) return
      if (force) delete record.unavailableJobLogs[jobId]
      const state: ReviewJobLogState = { checkId, log: null, loading: true, error: null }
      this.jobLogs[id] = state
      const current = this.jobLogs[id]
      const tasks = useBackgroundTasksStore()
      const failureKey = jobLogFailureKey(record, checkId, jobId)
      const source = { kind: 'component-progress' as const, repoPath: null,
        subject: PROVIDER_COPY.jobLogLoading, identityKey: failureKey }
      let cancelled = false
      const taskId = tasks.begin({ ...source, phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
        cancel: () => { cancelled = true } })
      const failLog = (message: string, code: string): void => {
        publishJobLogFailure(record, checkId, jobId, failureKey, message, code)
        tasks.fail(taskId, message, {
          available: () => retryableJobLog(record, checkId, jobId, failureKey) !== null,
          run: () => {
            const tab = retryableJobLog(record, checkId, jobId, failureKey)
            if (tab !== null) void this.openJobLog(tab.id, checkId, jobId, true)
          },
        },
          false, code, false, failureKey)
      }
      try {
        const result = await readJobLog({ repository: repository(record.context), checkId: jobId, searchQuery: null },
          () => this.records[id] === record && this.jobLogs[id] === current, () => cancelled)
        if (result === null) { tasks.abandon(taskId); return }
        if (cancelled && result.status === 'error') { tasks.finishClone(taskId, 'cancelled'); return }
        if (result.status === 'error') {
          if (isNonFailureOperation(result.error)) {
            if (isJobCancelled(result.error)) tasks.finishClone(taskId, 'cancelled')
            else tasks.abandon(taskId)
            return
          }
          if (String(result.error.code) === PROVIDER_JOB_LOG_UNAVAILABLE_CODE) record.unavailableJobLogs[jobId] = true
          current.error = result.error.message
          failLog(current.error, result.error.code)
          return
        }
        if (result.data.checkId !== jobId) {
          current.error = PROVIDER_COPY.jobLogMismatch
          failLog(current.error, 'validation')
          return
        }
        current.log = result.data
        tasks.settle(taskId)
        if (result.data.truncated) useBackgroundTasksStore().warn({ kind: 'component-progress',
          repoPath: null, subject: PROVIDER_COPY.jobLogLoading, identityKey: `${id}:${checkId}` }, PROVIDER_COPY.jobLogTruncated)
      } catch (reason: unknown) {
        if (this.records[id] === record && this.jobLogs[id] === current) {
          if (isNonFailureOperation(reason)) {
            if (isJobCancelled(reason)) tasks.finishClone(taskId, 'cancelled')
            else tasks.abandon(taskId)
            return
          }
          current.error = errorMessage(reason, PROVIDER_COPY.jobLogFailed)
          failLog(current.error, ipcErrorCode(reason) ?? 'ipc')
        }
      } finally {
        if (tasks.tasks.some(task => task.id === taskId && task.outcome === null)) tasks.abandon(taskId)
        if (this.jobLogs[id] === current) {
          current.loading = false
        }
      }
    },
    async sync(id: string): Promise<boolean> {
      const record = this.records[id]
      if (!record || record.busy || record.submitting || !retryAvailable(record)) return false
      if (!this.available(record)) { reportCachedOperationFailure(record, REVIEW_TAB_COPY.unavailable, 'sync'); return false }
      record.identityKey ??= taskIdentity(record.context)
      const generation = ++this.sequence
      record.generation = generation
      this.invalidateTasks(record, PR_LOAD_TASK_KINDS)
      record.busy = true
      record.error = null
      record.unavailable = null
      try {
        const result = await commands.syncPullRequests(repository(record.context))
        if (!this.current(id, record, generation)) return false
        if (result.status === 'error') { reportCachedLoadFailure(record, result.error.message, 'sync'); return false }
        await useReviewDraftsStore().refreshRepository(id)
        useMessagesStore().dismissKey(`provider-review-refresh:${record.identityKey}`)
        useMessagesStore().dismissKey(`provider-review-operation:${record.identityKey}:sync`)
        return true
      } catch (error) {
        if (this.current(id, record, generation)) reportCachedLoadFailure(record, errorMessage(error, PROVIDER_COPY.operationFailed), 'sync')
        return false
      } finally { if (this.current(id, record, generation)) record.busy = false }
    },
    available(record: ReviewTabState): boolean {
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === record.context.connectionId)
      if (account === undefined) return false
      record.providerKind = account.kind
      return true
    },
    current(id: string, record: ReviewTabState, generation: number): boolean {
      return this.records[id] === record && record.generation === generation
    },
    draft(id: string): ReviewDraft {
      const record = this.records[id]
      const head = record?.detail?.request.headOid
      return head === undefined ? { body: '', action: 'comment', revision: 0 }
        : record.drafts[head] ?? { body: '', action: 'comment', revision: 0 }
    },
    setDraft(id: string, value: Partial<Pick<ReviewDraft, 'body' | 'action'>>): void {
      const record = this.records[id]
      const head = record?.detail?.request.headOid
      if (!record || head === undefined) return
      record.drafts[head] = { ...this.draft(id), ...value, revision: ++this.sequence }
    },
    async load(id: string, retryKind?: typeof PR_LOAD_TASK_KINDS[number], options: { suppressFailureMessage?: boolean } = {}): Promise<boolean> {
      const suppressFailureMessage = options.suppressFailureMessage === true
      const record = this.records[id]
      if (!record || record.submitting || !retryAvailable(record)) return false
      const retry = reviewRetry(record.context, 'load')
      const previousFilesIdentityKey = record.detail === null
        ? this.closedRevisions[reviewScope(record.context)]?.filesIdentityKey ?? null : filesTaskIdentity(record, record.detail)
      const generation = ++this.sequence
      record.generation = generation
      this.invalidateTasks(record, PR_LOAD_TASK_KINDS)
      if (!this.available(record)) {
        const providers = useProvidersStore()
        const credentialPending = () => isCredentialPending(providers.accountLoadCode)
          || providers.unavailable.some(account => account.connectionId === record.context.connectionId
            && 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE && account.credentialStoreReason === 'promptPending')
        if (providers.accountsLoading) {
          await new Promise<void>(resolve => {
            const stop = watch(() => providers.accountsLoading, loading => {
              if (!loading) { stop(); resolve() }
            })
          })
        } else if (!credentialPending()) { providers.error = null; await providers.loadAccounts() }
        if (!this.current(id, record, generation)) return false
        if (!this.available(record)) {
          if (credentialPending()) {
            record.unavailable = { kind: 'credentialPending' }
            record.error = null
            record.busy = false
            queueReviewCredentialApproval(record)
            return false
          }
          const message = providers.error ?? REVIEW_TAB_COPY.unavailable
          reportCachedLoadFailure(record, message, 'load', suppressFailureMessage)
          if (!suppressFailureMessage) publishMissingAccountFailure(record.context, message)
          record.busy = false
          return false
        }
      }
      useMessagesStore().dismissKey(reviewAccountFailureKey(record.context))
      record.identityKey = taskIdentity(record.context)
      record.busy = true
      record.error = null
      record.unavailable = null
      record.filesPageError = null
      const tasks = useBackgroundTasksStore()
      const identityKey = record.identityKey ?? taskIdentity(record.context)
      const taskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'pr-load', subject: taskSubject(record.context), identityKey })
      record.loadTaskId = taskId
      try {
        const result = await retryTransientRead(() => commands.getProviderReview(repository(record.context), record.context.number),
          { wait: () => this.current(id, record, generation) })
        if (!this.current(id, record, generation)) return false
        if (!this.available(record)) {
          const message = REVIEW_TAB_COPY.unavailable
          record.error = record.detail === null ? message : null
          record.unavailable = unavailableState(message)
          tasks.fail(taskId, message, { available: retry.available, run: () => { void retry.run() } },
            !suppressFailureMessage)
          return false
        }
        if (result.status === 'error') {
          if (isNonFailureOperation(result.error)) {
            record.error = null
            record.unavailable = isCredentialPending(result.error.code) ? { kind: 'credentialPending' } : null
            tasks.abandon(taskId)
            if (record.unavailable?.kind === 'credentialPending') queueReviewCredentialApproval(record)
            return false
          }
          reportCachedLoadFailure(record, result.error.message, 'load', suppressFailureMessage)
          tasks.fail(taskId, result.error.message, { available: retry.available, run: () => { void retry.run() } },
            record.detail === null && !suppressFailureMessage, result.error.code, false,
            record.detail !== null && !suppressFailureMessage ? `provider-review-refresh:${identityKey}` : undefined,
            isTransientBusy(result.error))
          return false
        }
        if (record.detail !== null && mergeBaseKey(record.detail) !== mergeBaseKey(result.data)) {
          record.receipt = null
          record.linkedRepositoryPath = null
          record.linkedMergeBaseOid = null
          record.linkedMergeBaseKey = null
        }
        const scope = reviewScope(record.context)
        const previous = record.detail?.request ?? this.closedRevisions[scope]
        if ((previous?.baseOid ?? null) !== result.data.request.baseOid
          || (previous?.headOid ?? null) !== result.data.request.headOid) {
          retireReviewRevisionFailures(record.context, previous?.baseOid ?? null, previous?.headOid ?? null,
            previousFilesIdentityKey)
        }
        delete this.closedRevisions[scope]
        if (record.detail?.request.headOid !== result.data.request.headOid
          || record.detail?.request.baseOid !== result.data.request.baseOid) {
          delete this.jobLogs[id]
          record.unavailableJobLogs = {}
        }
        result.data.files.items = markRaw(result.data.files.items)
        record.detail = result.data
        record.unavailable = null
        useMessagesStore().dismissKey(`provider-review-refresh:${identityKey}`)
        const pagePrefix = reviewFailurePrefix('provider-review-page', record.context, result.data.request.headOid)
        for (const item of [...useMessagesStore().items]) {
          if (item.key.startsWith(pagePrefix) && item.text === PROVIDER_COPY.pageLimit) useMessagesStore().dismiss(item.id)
        }
        publishProviderCheckFailures(record.context, result.data.request.headOid,
          result.data.checks.items, result.data.checks.nextCursor === null ? result.data.checks.items : null)
        publishCheckEnrichmentDiagnostics(record.context, result.data.request.headOid, result.data.checks.diagnostics)
        if (result.data.checks.nextCursor === null) retireUnreportedCheckEnrichmentFailures(record.context,
          result.data.request.headOid, result.data.checks.diagnostics)
        for (const head of Object.keys(record.drafts)) {
          if (head !== result.data.request.headOid) delete record.drafts[head]
        }
        record.filesTruncated = 0
        record.pageCounts = { files: 1, comments: 1, checks: 1, statuses: 1 }
        const diagnostics = [...result.data.diagnostics]
        const reportedKinds = diagnostics.map(diagnostic => diagnosticTaskKind(diagnostic.kind))
        if (result.data.files.items.length === 0 && result.data.files.nextCursor === null) {
          const diagnostic = diagnostics.find(value => value.kind === 'files')
          if (diagnostic !== undefined) {
            const message = diagnostic.message
            record.filesPageError = message
            diagnostics.splice(diagnostics.indexOf(diagnostic), 1)
            const fileTask = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'pr-files', subject: taskSubject(record.context), identityKey })
            tasks.report(fileTask, 0, result.data.request.changedFiles)
            tasks.fail(fileTask, message, { available: retry.available, run: () => { void retry.run() } }, false,
              undefined, false, `provider-review-files:${identityKey}`)
            useToastStore().show({ key: `provider-review-files:${identityKey}`, kind: 'error', message: REVIEW_TAB_COPY.refreshFailed,
              details: message, action: { label: REVIEW_TAB_COPY.retry, identity: `provider-review-files:${identityKey}`,
                disabled: () => !retry.available(),
                run: async () => await retry.run() && currentReviewTab(record.context)?.record.filesPageError === null } })
          }
        }
        for (const diagnostic of diagnostics) {
          const kind = diagnosticTaskKind(diagnostic.kind)
          const message = diagnostic.message
          const diagnosticTask = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind, subject: taskSubject(record.context), identityKey })
          tasks.fail(diagnosticTask, message, { available: retry.available, run: () => { void retry.run() } })
        }
        for (const kind of PR_LOAD_TASK_KINDS) {
          if (kind === 'pr-load' || reportedKinds.includes(kind)) continue
          tasks.resolveFailure({ kind, repoPath: null, subject: taskSubject(record.context), identityKey })
          if (kind === 'pr-files') {
            tasks.resolveFailure({ kind, repoPath: null, subject: taskSubject(record.context),
              identityKey: filesTaskIdentity(record, result.data) })
            useMessagesStore().dismissKey(`provider-review-files:${identityKey}`)
          }
        }
        record.detail.diagnostics = []
        await useReviewDraftsStore().retryPullRequestIdAfterLoad(id)
        return true
      } catch (error) {
        if (this.current(id, record, generation)) {
          if (isNonFailureOperation(error)) {
            record.error = null
            record.unavailable = isCredentialPending(ipcErrorCode(error)) ? { kind: 'credentialPending' } : null
            tasks.abandon(taskId)
            if (record.unavailable?.kind === 'credentialPending') queueReviewCredentialApproval(record)
            return false
          }
          const message = errorMessage(error, PROVIDER_COPY.operationFailed)
          reportCachedLoadFailure(record, message, 'load', suppressFailureMessage)
          tasks.fail(taskId, message, { available: retry.available, run: () => { void retry.run() } },
            record.detail === null && !suppressFailureMessage, ipcErrorCode(error), false,
            record.detail !== null && !suppressFailureMessage ? `provider-review-refresh:${identityKey}` : undefined,
            isTransientBusy(error))
        }
        return false
      }
      finally {
        if (this.current(id, record, generation)) record.busy = false
        if (this.current(id, record, generation) && record.loadTaskId === taskId) {
          record.loadTaskId = null
          if (tasks.tasks.some(task => task.id === taskId)) tasks.settle(taskId)
        }
      }
    },
    setSectionError(record: ReviewTabState, detail: ProviderReviewDetail,
      section: ProviderReviewSection, cursor: string, value: string): void {
      if (section === 'files') record.filesPageError = value
      else {
        const headOid = detail.request.headOid
        const key = reviewPageFailureKey(record.context, headOid, section, cursor)
        useMessagesStore().add({ key, identity: { kind: section === 'comments' ? 'pr-comments' : 'pr-checks', subject: key },
          severity: 'error', source: PROVIDER_COPY.operationFailedTitle,
          text: PROVIDER_COPY.operationFailed, detail: value,
          action: { label: REVIEW_TAB_COPY.retry, identity: key,
            disabled: () => retryableReviewPage(record.context, headOid) === null,
            run: async () => { await this.retryPage(record.context, headOid, section, cursor) } } }, { toast: false })
      }
    },
    async retryPage(context: WorkspaceReview, headOid: string, section: ProviderReviewSection, cursor: string): Promise<void> {
      const tab = retryableReviewPage(context, headOid)
      if (tab === null) return
      if (!this.available(tab.record)) await useProvidersStore().loadAccounts()
      const available = retryableReviewPage(context, headOid)
      if (available === null || !this.available(available.record) || !await this.load(available.id)) return
      let current = retryableReviewPage(context, headOid)
      const pageLimit = reviewPageLimit(context, section)
      for (let page = 0; page <= pageLimit; page += 1) {
        if (current === null || current.record.detail === null) return
        const next = current.record.detail[section].nextCursor
        if (next === null) {
          const failureKey = reviewPageFailureKey(context, headOid, section, cursor)
          useMessagesStore().dismissKey(failureKey)
          const kind = section === 'comments' ? 'pr-comments' : section === 'files' ? null : 'pr-checks'
          if (kind !== null) useBackgroundTasksStore().resolveFailure({ kind, repoPath: null,
            subject: JSON.stringify([taskSubject(context), section]), identityKey: failureKey })
          return
        }
        if (!await this.more(current.id, section, cursor)) return
        if (next === cursor) return
        current = retryableReviewPage(context, headOid)
      }
    },
    async more(id: string, section: ProviderReviewSection, retryCursor?: string): Promise<boolean> {
      const record = this.records[id]
      const detail = record?.detail
      if (!record || !detail || (record.busy && section !== 'files') || record.submitting
        || (section === 'files' && record.filesPaging)) return false
      const cursor = detail[section].nextCursor
      if (cursor === null) return false
      const pageLimit = reviewPageLimit(record.context, section)
      const pageCount = record.pageCounts[section]
      const hardLimit = filesPageHardLimit(record, section, pageCount)
      if (hardLimit || (pageCount >= pageLimit && cursor !== retryCursor)) {
        if (section === 'files') record.filesPageError = null
        const headOid = detail.request.headOid
        const key = reviewPageFailureKey(record.context, headOid, section, cursor)
        const url = providerReviewLink(record.context, detail.request.webUrl)
        const retryAction = { label: REVIEW_TAB_COPY.retry, identity: key,
          disabled: () => retryableLimitedPage(record.context, headOid, section, cursor, pageCount) === null,
          run: async () => {
            const tab = retryableLimitedPage(record.context, headOid, section, cursor, pageCount)
            if (tab === null) return
            if (!this.available(tab.record)) await useProvidersStore().loadAccounts()
            const current = retryableLimitedPage(record.context, headOid, section, cursor, pageCount)
            if (current !== null && this.available(current.record)) await this.more(current.id, section, cursor)
          } }
        const messages = useMessagesStore()
        const messageId = messages.add({ key, identity: { kind: section === 'files' ? 'pr-files' : section === 'comments' ? 'pr-comments' : 'pr-checks', subject: key },
          severity: 'error', source: PROVIDER_COPY.operationFailedTitle, text: PROVIDER_COPY.pageLimit,
          action: url === null ? hardLimit ? undefined : retryAction
            : { label: PROVIDER_COPY.openProvider, identity: key,
            run: async () => { window.open(url, '_blank', 'noopener,noreferrer') } } }, { toast: false })
        if (url === null && hardLimit) {
          const retained = messages.items.find(item => item.id === messageId)
          if (retained?.action !== undefined) messages.retireAction(retained.id, retained.action)
        }
        return false
      }
      const generation = record.generation
      const tasks = useBackgroundTasksStore()
      const taskKind = section === 'comments' ? 'pr-comments' : section === 'files' ? null : 'pr-checks'
      const failureKey = reviewPageFailureKey(record.context, detail.request.headOid, section, cursor)
      const pageTaskId = taskKind === null ? null : tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: taskKind,
        subject: JSON.stringify([taskSubject(record.context), section]),
        identityKey: failureKey })
      const failPage = (message: string, code?: string): void => {
        this.setSectionError(record, detail, section, cursor, message)
        if (pageTaskId !== null) tasks.fail(pageTaskId, message,
          { available: () => retryableReviewPage(record.context, detail.request.headOid) !== null,
            run: () => { void this.retryPage(record.context, detail.request.headOid, section, cursor) } },
          false, code, false, failureKey)
      }
      if (pageTaskId !== null) tasks.report(pageTaskId, detail[section].items.length, null)
      if (!this.available(record)) { failPage(REVIEW_TAB_COPY.unavailable); return false }
      if (section === 'files') record.filesPaging = true
      else record.busy = true
      try {
        const result = await retryTransientRead(() => commands.loadProviderReviewPage(
          repository(record.context), record.context.number, detail.request.headOid, section, cursor),
        { wait: () => this.current(id, record, generation) && record.detail === detail })
        if (!this.current(id, record, generation) || record.detail !== detail) return false
        if (!this.available(record)) { failPage(REVIEW_TAB_COPY.unavailable); return false }
        if (result.status === 'error') {
          if (isNonFailureOperation(result.error)) {
            if (pageTaskId !== null) tasks.abandon(pageTaskId)
            return false
          }
          failPage(result.error.message, result.error.code)
          return false
        }
        const page = result.data
        if (page.kind !== section) {
          failPage(REVIEW_TAB_COPY.refreshFailed, 'validation')
          return false
        }
        switch (page.kind) {
          case 'files': detail.files.items = markRaw([...detail.files.items, ...page.page.items]); detail.files.nextCursor = page.page.nextCursor; break
          case 'comments': detail.comments.items.push(...page.page.items); detail.comments.nextCursor = page.page.nextCursor; break
          case 'checks':
            detail.checks.items.push(...page.page.items)
            detail.checks.nextCursor = page.page.nextCursor
            detail.checks.diagnostics.push(...page.page.diagnostics)
            publishProviderCheckFailures(record.context, detail.request.headOid,
              page.page.items, detail.checks.nextCursor === null ? detail.checks.items : null)
            publishCheckEnrichmentDiagnostics(record.context, detail.request.headOid, page.page.diagnostics)
            if (detail.checks.nextCursor === null) retireUnreportedCheckEnrichmentFailures(record.context,
              detail.request.headOid, detail.checks.diagnostics)
            break
          case 'statuses': detail.statuses.items.push(...page.page.items); detail.statuses.nextCursor = page.page.nextCursor; break
        }
        record.pageCounts[section]++
        if (pageTaskId !== null) {
          tasks.report(pageTaskId, detail[section].items.length, null)
          tasks.settle(pageTaskId)
        }
        useMessagesStore().dismissKey(failureKey)
        return true
      } catch (error) {
        if (this.current(id, record, generation)) {
          if (isNonFailureOperation(error)) {
            if (pageTaskId !== null) tasks.abandon(pageTaskId)
            return false
          }
          const message = errorMessage(error, PROVIDER_COPY.operationFailed)
          failPage(message, ipcErrorCode(error))
        }
        return false
      } finally {
        if (pageTaskId !== null && tasks.tasks.some(task => task.id === pageTaskId)) tasks.abandon(pageTaskId)
        if (this.current(id, record, generation)) {
          if (section === 'files') record.filesPaging = false
          else record.busy = false
        }
      }
    },
    async retryCheckEnrichment(id: string, headOid: string): Promise<void> {
      const current = () => this.records[id]?.detail?.request.headOid === headOid
      if (!current() || !await this.load(id)) return
      for (let page = 0; page < PROVIDER_PAGE_LIMIT; page += 1) {
        const record = this.records[id]
        if (!current() || record?.detail === null || record?.detail === undefined) return
        const next = record.detail.checks.nextCursor
        if (next === null) return
        if (!await this.more(id, 'checks')) return
      }
    },
    async retryProviderCheck(id: string, headOid: string, subject: string): Promise<void> {
      const current = () => this.records[id]?.detail?.request.headOid === headOid
      if (!current() || !await this.load(id)) return
      for (let page = 0; page < PROVIDER_PAGE_LIMIT; page += 1) {
        const record = this.records[id]
        if (!current() || record?.detail === null || record?.detail === undefined) return
        const checks = record.detail.checks
        if (checks.items.some(check => providerCheckSubject(record.context, headOid, check) === subject)
          || checks.nextCursor === null) return
        if (!await this.more(id, 'checks')) return
      }
    },
    async moreFilesWindow(id: string, generation: number, total: number | null): Promise<boolean> {
      const record = this.records[id]
      const detail = record?.detail
      const cursor = detail?.files.nextCursor
      if (!record || !detail || cursor === null || cursor === undefined || record.filesPaging) return false
      if (total === null) return this.more(id, 'files')
      const remaining = Math.max(0, total - detail.files.items.length)
      const count = Math.min(GITHUB_CHANGED_FILES_PAGE_CONCURRENCY,
        Math.ceil(remaining / GITHUB_CHANGED_FILES_PAGE_SIZE))
      if (count <= 1) return this.more(id, 'files')
      const cursors = githubFileWindowCursors(cursor, count)
      if (cursors === null) return this.more(id, 'files')
      record.filesPaging = true
      try {
        const results = await Promise.all(cursors.map(pageCursor => retryTransientRead(() => commands.loadProviderReviewPage(
          repository(record.context), record.context.number, detail.request.headOid, 'files', pageCursor,
        ), { wait: () => this.current(id, record, generation) && record.detail === detail })))
        if (!this.current(id, record, generation) || record.detail !== detail) return false
        if (!this.available(record)) { this.setSectionError(record, detail, 'files', cursor, REVIEW_TAB_COPY.unavailable); return false }
        for (const [index, result] of results.entries()) {
          if (detail.files.nextCursor === null) break
          const pageCursor = cursors[index]
          if (pageCursor === undefined) return false
          if (result.status === 'error') {
            if (isNonFailureOperation(result.error)) return false
            this.setSectionError(record, detail, 'files', pageCursor, result.error.message)
            return false
          }
          if (result.data.kind !== 'files') {
            this.setSectionError(record, detail, 'files', pageCursor, REVIEW_TAB_COPY.refreshFailed)
            return false
          }
          const expectedNext = cursors[index + 1]
          if (expectedNext !== undefined && result.data.page.nextCursor !== null
            && new URL(result.data.page.nextCursor).searchParams.get('page') !== new URL(expectedNext).searchParams.get('page')) {
            this.setSectionError(record, detail, 'files', pageCursor, REVIEW_TAB_COPY.refreshFailed)
            return false
          }
          detail.files.items = markRaw([...detail.files.items, ...result.data.page.items])
          detail.files.nextCursor = result.data.page.nextCursor
          record.pageCounts.files++
        }
        return true
      } catch (reason: unknown) {
        if (this.current(id, record, generation) && !isNonFailureOperation(reason)) {
          this.setSectionError(record, detail, 'files', cursor, errorMessage(reason, PROVIDER_COPY.operationFailed))
        }
        return false
      } finally {
        if (this.current(id, record, generation)) record.filesPaging = false
      }
    },
    async autoPageFiles(id: string): Promise<void> {
      const record = this.records[id]
      if (!record || record.busy || record.detail === null || record.filesTruncated > 0 && record.filesPageError === null) return
      const generation = record.generation
      if (record.filesPagingGeneration === generation) return
      record.filesAutoPaging = true
      record.filesPagingGeneration = generation
      record.filesPageError = null
      const tasks = useBackgroundTasksStore()
      const filesDetail = record.detail
      const total = filesDetail.request.changedFiles
      const filesIdentity = filesTaskIdentity(record, filesDetail)
      const taskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'pr-files', subject: taskSubject(record.context),
        identityKey: filesIdentity })
      record.filesTaskId = taskId
      tasks.report(taskId, record.detail?.files.items.length ?? 0, total)
      try {
        while (this.current(id, record, generation)) {
          const detail = record.detail
          const isGitHub = useProvidersStore().accounts.find(account => account.connectionId === record.context.connectionId)?.kind === 'gitHub'
          if (detail !== null && isGitHub && detail.files.nextCursor !== null
            && (detail.files.items.length >= GITHUB_CHANGED_FILES_LIMIT
              || record.pageCounts.files >= GITHUB_CHANGED_FILES_PAGE_LIMIT)) detail.files.nextCursor = null
          const cursor = detail?.files.nextCursor ?? null
          if (cursor === null) break
          const loaded = isGitHub ? await this.moreFilesWindow(id, generation, total) : await this.more(id, 'files')
          if (!this.current(id, record, generation)) return
          if (!loaded) {
            if (record.filesPageError === null) return
            break
          }
          tasks.report(taskId, detail?.files.items.length ?? 0, total)
        }
        if (!this.current(id, record, generation)) return
        const loadedCount = record.detail?.files.items.length ?? 0
        if (record.filesPageError !== null) {
          record.filesTruncated = total === null ? 0 : Math.max(0, total - loadedCount)
          tasks.fail(taskId, record.filesPageError, { available: () => currentReviewTab(record.context)?.record.detail?.request.baseOid === filesDetail.request.baseOid
            && currentReviewTab(record.context)?.record.detail?.request.headOid === filesDetail.request.headOid,
            run: () => { const tab = currentReviewTab(record.context); if (tab !== null) this.retryFilesAutoPage(tab.id) } })
          return
        }
        if (total === null || loadedCount === total) {
          tasks.report(taskId, loadedCount, total)
          tasks.settle(taskId)
          return
        }
        const recovered = await this.loadFilesFromLinkedRepository(id, record, generation)
        if (!this.current(id, record, generation)) return
        if (recovered.interrupted === true) return
        if (recovered.recovered) {
          tasks.report(taskId, record.detail?.files.items.length ?? 0, total)
          tasks.settle(taskId)
          return
        }
        const missing = Math.max(0, total - (record.detail?.files.items.length ?? 0))
        const github = useProvidersStore().accounts.find(account => account.connectionId === record.context.connectionId)?.kind === 'gitHub'
        const warning = REVIEW_TAB_COPY.filesTruncated(missing, github)
        record.filesTruncated = missing
        tasks.fail(taskId, warning, filesDetail.request.baseOid === null ? null : { available: () => currentReviewTab(record.context)?.record.detail?.request.baseOid === filesDetail.request.baseOid
          && currentReviewTab(record.context)?.record.detail?.request.headOid === filesDetail.request.headOid,
          run: () => { const tab = currentReviewTab(record.context); if (tab !== null) this.retryFilesAutoPage(tab.id) } },
        !recovered.published)
      } finally {
        if (record.filesTaskId === taskId) {
          record.filesTaskId = null
          record.filesAutoPaging = false
          record.filesPagingGeneration = null
          if (tasks.tasks.some(task => task.id === taskId)) tasks.abandon(taskId)
        }
      }
    },
    async loadFilesFromLinkedRepository(id: string, record: ReviewTabState, generation: number): Promise<LinkedFilesRecovery> {
      const detail = record.detail
      if (detail?.request.baseOid === null || detail?.request.baseOid === undefined
        || detail.request.changedFiles === null) return INCOMPLETE_LINKED_FILES
      const baseOid = detail.request.baseOid
      const current = () => this.current(id, record, generation) && record.detail === detail
      try {
        const resolution = await retryTransientRead(() => commands.resolveReviewTabRepository(record.context.connectionId, record.context.remoteId),
          { wait: current })
        if (!current()) return INCOMPLETE_LINKED_FILES
        if (resolution.status === 'error') {
          return publishLinkedFilesFailure(record.context, detail, 'repository', resolution.error)
        }
        useMessagesStore().dismissKey(linkedFilesFailureKey(record.context, detail, 'repository'))
        const mergeBase = await retryTransientRead(() => commands.resolveMergeBase(
          resolution.data.repoPath,
          baseOid,
          detail.request.headOid,
        ), { wait: current })
        if (!current()) return INCOMPLETE_LINKED_FILES
        if (mergeBase.status === 'error') {
          return publishLinkedFilesFailure(record.context, detail, 'merge-base', mergeBase.error)
        }
        useMessagesStore().dismissKey(linkedFilesFailureKey(record.context, detail, 'merge-base'))
        const diff = await retryTransientRead(() => commandsForOwner(this).listDiffFiles(resolution.data.repoPath, {
          kind: 'treeToTree', oldSha: mergeBase.data, newSha: detail.request.headOid,
        }, null), { wait: current })
        if (!current()) return INCOMPLETE_LINKED_FILES
        if (isSuperseded(diff)) return INTERRUPTED_LINKED_FILES
        if (diff.status === 'error') {
          return publishLinkedFilesFailure(record.context, detail, 'diff', diff.error)
        }
        useMessagesStore().dismissKey(linkedFilesFailureKey(record.context, detail, 'diff'))
        useMessagesStore().dismissKey(linkedFilesFailureKey(record.context, detail, 'request'))
        const files = providerFilesFromDiff(diff.data)
        const providerPaths = new Set(detail.files.items.flatMap(file => (
          [file.path, file.previousPath].filter((path): path is string => path !== null)
        )))
        const localPaths = new Set(files.flatMap(file => (
          [file.path, file.previousPath].filter((path): path is string => path !== null)
        )))
        if ([...providerPaths].some(path => !localPaths.has(path))) return INCOMPLETE_LINKED_FILES
        const providerEntries = new Set(detail.files.items.map(file => file.path))
        const appended = files.filter(file => !providerEntries.has(file.path))
        const combinedCount = detail.files.items.length + appended.length
        if (combinedCount !== detail.request.changedFiles) return INCOMPLETE_LINKED_FILES
        detail.files.items = markRaw([...detail.files.items, ...appended])
        detail.files.nextCursor = null
        const filePagePrefix = `${reviewFailurePrefix('provider-review-page', record.context, detail.request.headOid)}${JSON.stringify('files')},`
        for (const item of [...useMessagesStore().items]) {
          if (item.key.startsWith(filePagePrefix)) {
            useMessagesStore().dismiss(item.id)
          }
        }
        record.linkedRepositoryPath = resolution.data.repoPath
        record.linkedMergeBaseOid = mergeBase.data
        record.linkedMergeBaseKey = mergeBaseKey(detail)
        record.filesTruncated = 0
        useBackgroundTasksStore().resolveFailure({ kind: 'pr-files', repoPath: null,
          subject: taskSubject(record.context), identityKey: filesTaskIdentity(record, detail) })
        return RECOVERED_LINKED_FILES
      } catch (reason: unknown) {
        if (!current()) return INCOMPLETE_LINKED_FILES
        return publishLinkedFilesFailure(record.context, detail, 'request', reason)
      }
    },
    async retryFilesAutoPage(id: string): Promise<void> {
      const record = this.records[id]
      if (!record) return
      if (!this.available(record)) await useProvidersStore().loadAccounts()
      if (this.records[id] !== record || !this.available(record)) return
      record.filesPageError = null
      record.filesTruncated = 0
      await this.autoPageFiles(id)
    },
    async submit(id: string): Promise<void> {
      const record = this.records[id]
      const detail = record?.detail
      if (!record || !detail || record.busy || record.submitting || (record.receipt !== null && !record.receipt.confirmed)) return
      if (!this.available(record)) { reportCachedOperationFailure(record, REVIEW_TAB_COPY.unavailable, 'submit'); return }
      const draft = { ...this.draft(id) }
      if (!detail.actions.includes(draft.action)) { reportCachedOperationFailure(record, PROVIDER_COPY.reviewUnavailable, 'submit'); return }
      const head = detail.request.headOid
      const generation = record.generation
      record.submitting = true
      record.error = null
      try {
        const result = await commands.submitProviderReview({ repository: repository(record.context), number: record.context.number,
          expectedHead: head, action: draft.action, body: draft.body })
        if (!this.current(id, record, generation)) return
        if (result.status === 'error') { reportCachedOperationFailure(record, result.error.message, 'submit'); return }
        useMessagesStore().dismissKey(`provider-review-operation:${record.identityKey ?? taskIdentity(record.context)}:submit`)
        record.receipt = result.data
        if (result.data.confirmed) useMessagesStore().add({ key: `review-receipt:${id}:${result.data.detail}`,
          severity: 'info', source: PROVIDER_COPY.title, text: `${PROVIDER_COPY.confirmed} ${result.data.detail}` })
        if (result.data.confirmed && record.drafts[head]?.revision === draft.revision) delete record.drafts[head]
      } catch (error) {
        if (!this.current(id, record, generation)) return
        reportCachedOperationFailure(record, errorMessage(error, PROVIDER_COPY.operationFailed), 'submit')
        record.receipt = { confirmed: false, receiptId: null, detail: PROVIDER_COPY.uncertain }
      } finally { if (this.current(id, record, generation)) record.submitting = false }
    },
  },
})
