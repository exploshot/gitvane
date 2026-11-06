import { isCredentialPending } from '@/utils/transientErrors'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { defineStore } from 'pinia'
import { type Ref, watch } from 'vue';
import { commands } from '@/api/ipcCommands';
import { retryCredentialStore } from '@/api/credentialStore';
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore';
import { credentialCauseForCode } from '@/utils/credentialCauses';
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh';
import { ISSUE_FILTER_IDS, ISSUE_LOOKUP_LIMIT_IDENTITY, ISSUE_MENTION_LOOKUP_LIMIT, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, ISSUE_SYNC_FAILURE_BACKOFF_MS, ISSUE_SYNC_INTERVAL_MS, ISSUE_TRACKER_BUSY_RETRY_MAX_DELAY_MS, ISSUE_TRACKER_FIRST_OFFSET, REPOSITORY_ISSUES_COPY as copy, trackerIssueToastKey } from '@/constants/repositoryIssues';
import { type BackgroundTaskId, type BackgroundTaskRetry, TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks';
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks';
import { useProvidersStore } from '@/stores/providers';
import { useMessagesStore } from '@/stores/messages';
import { useIssueTrackerStore } from '@/stores/issueTracker';
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents';
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink';
import { issueWorkBranchName, parseBranchIssueReferences, referenceMatchesRepository } from '@/composables/issueReferences';
import { isRepositoryAuthorizationError, isUnavailableRemoteSessionError, isUnavailableRepositoryError, trackerFailureDetail } from '@/composables/issueErrors';
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors';
import { REVIEW_RATE_LIMIT_PATTERN, REVIEW_RATE_LIMIT_RETRY_PATTERN } from '@/constants/reviewTabs';
import { ipcErrorCode, isTransientBusy, transientWaitExpired, waitDeadlineExceeded } from '@/utils/ipcError';
import { ISSUE_WORK_START_POINT, ISSUE_WORK_SLUG_MAX_LENGTH, ISSUE_WORK_EMPTY_SLUG } from '@/constants/repositoryIssues';
import type { ProviderIssue, ProviderRepository, RepositoryTrackerBinding, TrackerIssuePreview, TrackerIssueListFailure } from '@/types/generated/bindings';
import type { IssueIntakeState, IssueDetailState } from '@/composables/useIssueIntake';


type Navigation = 'initial' | 'refresh' | 'sync' | 'state' | 'next' | 'previous'
type ProviderIssueFailure = { kind: 'rateLimited'; retryAt: number | null } | { kind: 'unavailable' }
const TRACKER_MESSAGE_IDENTITY = { list: 'tracker-list', lookup: 'tracker-lookup' } as const
const ISSUE_READ_SUPERSEDED = Symbol('issue-read-superseded')
async function retryBusyUntilCurrent<T extends { status: 'ok' | 'error'; error?: unknown }>(
  request: () => Promise<T>, current: () => boolean): Promise<T> {
  let delayMs: number = TRANSIENT_READ_RETRY.initialDelayMs
  const startedAt = Date.now()
  for (;;) {
    if (!current()) throw ISSUE_READ_SUPERSEDED
    if (transientWaitExpired(startedAt)) return waitDeadlineExceeded() as unknown as T
    try {
      const result = await request()
      if (!current()) throw ISSUE_READ_SUPERSEDED
      if (result.status !== 'error' || !isTransientBusy(result.error)) return result
    } catch (reason: unknown) {
      if (reason === ISSUE_READ_SUPERSEDED || !isTransientBusy(reason)) throw reason
    }
    await new Promise<void>(resolve => setTimeout(resolve, delayMs))
    delayMs = Math.min(ISSUE_TRACKER_BUSY_RETRY_MAX_DELAY_MS, delayMs * TRANSIENT_READ_RETRY.multiplier)
  }
}
function publishIssueLink(path: string, message: string): void {
  useMessagesStore().add({ key: `repository-issues:link:${path}`,
    identity: { kind: 'repository-provider-link', subject: path }, severity: 'warning',
    source: copy.title, text: message })
}

function publishIssueBranch(path: string, issueId: string, outcome: 'invalid' | 'failed' | 'created'): void {
  const messages = useMessagesStore()
  const key = JSON.stringify(['issue-branch', path, issueId])
  if (outcome === 'created') messages.dismissKey(key)
  messages.add({ key, severity: outcome === 'created' ? 'info' : 'error',
    source: copy.title, text: outcome === 'created' ? copy.branchCreated : copy.branchFailed,
    detail: outcome === 'invalid' ? copy.invalidIssueId : undefined })
}

function publishIssueOpenFailure(scope: string, issueId: string | number): void {
  useMessagesStore().add({ key: JSON.stringify(['repository-issue-open', scope, issueId]), severity: 'error',
    source: copy.title, text: copy.openFailed })
}

function publishTrackerUnconfigured(path: string): void {
  useMessagesStore().add({ key: `repository-issues:tracker:${path}`,
    identity: { kind: 'repository-provider-link', subject: `${path}:tracker` },
    severity: 'warning', source: copy.title, text: copy.trackerUnconfigured })
}

function publishIssueIntakeUnavailable(repoPath: string | null, message: string): void {
  useMessagesStore().add({ key: `repository-issues:state:${repoPath ?? ''}`,
    severity: repoPath === null ? 'warning' : 'error', source: copy.title, text: message })
}
interface IssueIntakeRequestsContext {
  props: Readonly<{ repoPath: string | null }>
  state: Ref<IssueIntakeState>
  issues: Ref<ProviderIssue[]>
  trackerIssues: Ref<TrackerIssuePreview[]>
  mentionedProviderIssues: Ref<Map<number, ProviderIssue>>
  mentionedTrackerIssues: Ref<Map<string, TrackerIssuePreview>>
  lookupFailures: Ref<Map<string, string>>
  trackerBindings: Ref<RepositoryTrackerBinding[]>
  trackerLoading: Ref<boolean>
  trackerError: Ref<string | null>
  trackerOffsets: Ref<Map<string, number | null>>
  trackerPages: Ref<Map<string, number[]>>
  trackerHosts: Ref<Map<string, string>>
  trackerSources: Ref<Map<string, typeof ISSUE_SOURCE_IDS.youtrack | typeof ISSUE_SOURCE_IDS.jira>>
  mentioned: Ref<Set<string>>
  mentionsReady: Ref<boolean>
  providerListReady: Ref<boolean>
  trackerListReady: Ref<boolean>
  filter: Ref<typeof ISSUE_FILTER_IDS[keyof typeof ISSUE_FILTER_IDS]>
  source: Ref<typeof ISSUE_SOURCE_IDS[keyof typeof ISSUE_SOURCE_IDS]>
  issueState: Ref<typeof ISSUE_STATE_IDS[keyof typeof ISSUE_STATE_IDS]>
  providerLogin: Ref<string | null>
  providerSource: Ref<typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab>
  branchLinks: Ref<Map<string, string[]>>
  lastSyncedAt: Ref<number | null>
  history: Ref<(string | null)[]>
  cursor: Ref<string | null>
  nextCursor: Ref<string | null>
  loading: Ref<boolean>
  loadError: Ref<string | null>
  selectedKey: Ref<string | null>
  detailState: Ref<IssueDetailState>
  menuKey: Ref<string | null>
  background: ReturnType<typeof useBackgroundTasksStore>
  messages: ReturnType<typeof useMessagesStore>
  generation: Ref<number>
  detailRequest: Ref<number>
  trackerRequest: Ref<number>
  mentionRequest: Ref<number>
  issueLookupRequest: Ref<number>
  providerRequest: Ref<number>
  nextSyncAt: Ref<number>
  getRepository: () => ProviderRepository | null
  setRepository: (value: ProviderRepository | null) => void
  clearSyncTimer: () => void
  scheduleSync: () => void
}
export const useIssueIntakeRequestsStore = defineStore('issueIntakeRequests', () => {
async function createWorkBranch(path: string, id: string, title: string, current: () => boolean): Promise<string | null> {
  const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, ISSUE_WORK_SLUG_MAX_LENGTH).replace(/^-+|-+$/g, '') || ISSUE_WORK_EMPTY_SLUG
  const branchName = issueWorkBranchName(id, slug)
  if (branchName === null) { publishIssueBranch(path, id, 'invalid'); return null }
  try {
    const result = await commands.createBranch(path, { branchName, startPoint: ISSUE_WORK_START_POINT })
    if (!current()) return null
    publishIssueBranch(path, id, result.status === 'error' ? 'failed' : 'created')
    return result.status === 'ok' ? branchName : null
  } catch {
    if (current()) publishIssueBranch(path, id, 'failed')
    return null
  }
}

async function openProviderIssue(target: ProviderRepository, number: number): Promise<void> {
  try {
    const result = await commands.openProviderIssueInBrowser(target, number)
    if (result.status === 'error') publishIssueOpenFailure(target.fullPath, number)
  } catch {
    publishIssueOpenFailure(target.fullPath, number)
  }
}

async function openTrackerIssue(path: string, connectionId: string, issueId: string): Promise<void> {
  try {
    const result = await commands.openIssueTrackerIssue(path, connectionId, issueId)
    if (result.status === 'error') publishIssueOpenFailure(path, issueId)
  } catch {
    publishIssueOpenFailure(path, issueId)
  }
}

async function trackerDetail(path: string, connectionId: string, issueId: string, isCurrent: () => boolean,
  retry: () => Promise<void>): Promise<
  { kind: 'stale' } | { kind: 'unavailableRepository'; reason: unknown }
  | { kind: 'pending' } | { kind: 'failed'; reason: string; code: string | null } | { kind: 'ready'; issue: TrackerIssuePreview }> {
  const key = JSON.stringify(['issue-detail', path, connectionId, issueId])
  const pending = () => {
    useMessagesStore().dismissKey(key)
    return { kind: 'pending' as const }
  }
  const fail = (reason: string, code: string | null) => {
    useMessagesStore().add({ key,
      failure: { kind: 'issues', repository: path, provider: connectionId, code: code ?? undefined },
      severity: 'error', source: copy.title, text: reason,
      action: { label: BACKGROUND_TASK_COPY.retry, identity: key,
        disabled: () => !isCurrent(), run: retry } })
    return { kind: 'failed' as const, reason, code }
  }
  try {
    const result = await retryBusyUntilCurrent(() => commands.getIssueTrackerPreview(path, connectionId, issueId), isCurrent)
    if (!isCurrent()) return { kind: 'stale' }
    if (result.status === 'error') {
      if (isCredentialPending(ipcErrorCode(result.error))) return pending()
      if (classifyProviderRepositoryError(result.error) === 'unavailable') return { kind: 'unavailableRepository', reason: result.error }
      return fail(copy.connectionUnavailable, ipcErrorCode(result.error) ?? null)
    }
    const outcome = result.data
    const identity = outcome.kind === 'found' ? outcome.issue : outcome
    if (identity.connectionId !== connectionId || identity.issueId !== issueId) return fail(copy.invalidResponse, null)
    if (outcome.kind === 'found') {
      useMessagesStore().dismissKey(key)
      return { kind: 'ready', issue: outcome.issue }
    }
    return fail(outcome.kind === 'notFound' ? copy.issueNotFound
      : outcome.kind === 'signInRequired' ? copy.signInRequired : trackerFailureDetail(outcome.reason), null)
  } catch (error) {
    if (!isCurrent()) return { kind: 'stale' }
    if (isCredentialPending(ipcErrorCode(error))) return pending()
    if (classifyProviderRepositoryError(error) === 'unavailable') return { kind: 'unavailableRepository', reason: error }
    return fail(copy.connectionUnavailable, ipcErrorCode(error) ?? null)
  }
}
function create(context: IssueIntakeRequestsContext) {
  const { props, state, issues, trackerIssues, mentionedProviderIssues, mentionedTrackerIssues,
    lookupFailures, trackerBindings, trackerLoading, trackerError, trackerOffsets, trackerPages,
    trackerHosts, trackerSources, mentioned, mentionsReady, providerListReady, trackerListReady, filter, source,
    issueState, providerLogin, providerSource, branchLinks, lastSyncedAt, history, cursor,
    nextCursor, loading, loadError, selectedKey, detailState, menuKey, background, messages,
    generation, detailRequest, trackerRequest, mentionRequest, issueLookupRequest,
    providerRequest, nextSyncAt, clearSyncTimer, scheduleSync } = context
  let pendingTrackerTask: BackgroundTaskId | null = null
  function abandonPendingTracker(): void {
    if (pendingTrackerTask === null) return
    background.abandon(pendingTrackerTask)
    pendingTrackerTask = null
  }
  const stopTrackerNotice = watch(() => props.repoPath !== null && state.value.kind === 'ready'
    && (source.value === ISSUE_SOURCE_IDS.youtrack || source.value === ISSUE_SOURCE_IDS.jira)
    && trackerListReady.value && trackerBindings.value.length === 0
    && !trackerLoading.value && trackerError.value === null, available => {
    if (available && props.repoPath !== null) publishTrackerUnconfigured(props.repoPath)
  }, { flush: 'sync' })
  function providerIssueFailure(reason: unknown): ProviderIssueFailure {
    if (typeof reason !== 'object' || reason === null || !('message' in reason) || typeof reason.message !== 'string'
      || !REVIEW_RATE_LIMIT_PATTERN.test(reason.message)) return { kind: 'unavailable' }
    const retry = REVIEW_RATE_LIMIT_RETRY_PATTERN.exec(reason.message)
    return { kind: 'rateLimited', retryAt: retry === null ? null : Date.now() + Number(retry[1]) * MILLISECONDS_PER_SECOND }
  }
  function providerFailureDetail(reason: unknown): string {
    const failure = providerIssueFailure(reason)
    return failure.kind === 'rateLimited' ? copy.providerRateLimited(failure.retryAt) : copy.providerUnavailable
  }
  function canRetryMention(path: string): boolean {
    return path === props.repoPath && (filter.value === ISSUE_FILTER_IDS.mentioned || issueState.value === ISSUE_STATE_IDS.closed)
      && mentionsReady.value && providerListReady.value && trackerListReady.value
  }
  function failure(path: string, automatic = false, reason?: unknown,
    operation: 'provider' | 'branches' | 'lookup' = 'provider', subject = '', tracked = false): void {
    const code = ipcErrorCode(reason)
    const cause = credentialCauseForCode(code)
    const message = cause?.text ?? copy.loadFailed
    if (automatic) loadError.value = message
    const reload = async (backgroundRetry: boolean) => {
      if (operation === 'branches') await loadMentions(path, generation.value)
      else if (operation === 'lookup') await loadMentionedIssues(path, generation.value, backgroundRetry,
        subject === ISSUE_LOOKUP_LIMIT_IDENTITY ? undefined : subject)
      else await loadPage(cursor.value, generation.value, 'refresh')
    }
    const retry = async (backgroundRetry = false) => {
      if (cause !== null) await retryCredentialStore(() => reload(backgroundRetry))
      else await reload(backgroundRetry)
    }
    if (!tracked) background.recordFailure({ kind: 'issues', repoPath: path,
      subject: operation === 'provider' ? copy.title : operation === 'branches' ? copy.branches : copy.linkedIssues,
      identityKey: operation === 'lookup' ? JSON.stringify([path, subject]) : path }, message,
      { available: () => operation === 'lookup' ? canRetryMention(path) : path === props.repoPath,
        run: () => { void retry(true).catch(error => failure(path, true, error, operation, subject)) },
        label: cause?.label }, automatic, code)
    if (!automatic) messages.add({ key: operation === 'provider' ? `repository-issues:${path}` : `repository-issues:${operation}:${path}:${subject}`,
      failure: { kind: 'issues', repository: path, code },
      severity: 'error', source: copy.title, text: message,
      detail: cause !== null ? undefined : providerFailureDetail(reason),
      action: { label: cause?.label ?? BACKGROUND_TASK_COPY.retry,
        identity: operation === 'provider' ? `repository-issues:${path}` : `repository-issues:${operation}:${path}:${subject}`,
        disabled: () => operation === 'lookup' ? !canRetryMention(path) : path !== props.repoPath,
        run: retry } })
  }

  function credentialStoreUnavailable(): void {
    generation.value += 1
    clearSyncTimer()
    loading.value = false
    trackerLoading.value = false
    if (props.repoPath !== null) {
      messages.dismissKey(trackerIssueToastKey(props.repoPath, 'list'))
      for (const entry of background.failures.filter(entry => entry.repoPath === props.repoPath
        && entry.subject === copy.trackerIssues)) background.dismiss(entry.id)
    }
    state.value = { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable, code: CREDENTIAL_STORE_PENDING_CODE }
  }

  function unavailableRepository(error?: unknown, stateOverride?: IssueIntakeState): void {
    abandonPendingTracker()
    if (props.repoPath !== null) {
      background.abandonOwner(props.repoPath, ['issues'])
    }
    generation.value += 1
    providerRequest.value += 1
    detailRequest.value += 1
    trackerRequest.value += 1
    mentionRequest.value += 1
    issueLookupRequest.value += 1
    clearSyncTimer()
    context.setRepository(null)
    providerLogin.value = null
    issues.value = []
    trackerIssues.value = []
    trackerBindings.value = []
    trackerOffsets.value = new Map()
    trackerPages.value = new Map()
    trackerHosts.value = new Map()
    trackerSources.value = new Map()
    mentionedProviderIssues.value = new Map()
    mentionedTrackerIssues.value = new Map()
    mentioned.value = new Set()
    mentionsReady.value = false
    providerListReady.value = false
    trackerListReady.value = false
    lookupFailures.value = new Map()
    branchLinks.value = new Map()
    history.value = []
    cursor.value = null
    nextCursor.value = null
    lastSyncedAt.value = null
    loading.value = false
    trackerLoading.value = false
    loadError.value = null
    trackerError.value = null
    selectedKey.value = null
    detailState.value = { kind: 'idle' }
    menuKey.value = null
    state.value = stateOverride ?? (isRepositoryAuthorizationError(error)
      ? { kind: 'authorization', message: copy.authorization }
      : { kind: 'unavailable', scope: 'repository', message: copy.unavailable })
    if (state.value.kind === 'authorization' || state.value.kind === 'unavailable') {
      publishIssueIntakeUnavailable(props.repoPath, state.value.message)
    }
  }

  async function resolve(path: string | null): Promise<void> {
    abandonPendingTracker()
    const owner = ++generation.value
    providerRequest.value += 1
    context.setRepository(null)
    providerLogin.value = null
    issues.value = []
    mentionedProviderIssues.value = new Map()
    mentionedTrackerIssues.value = new Map()
    lookupFailures.value = new Map()
    trackerBindings.value = []
    mentionsReady.value = false
    providerListReady.value = false
    trackerListReady.value = false
    issueLookupRequest.value += 1
    history.value = []
    cursor.value = null
    nextCursor.value = null
    loading.value = false
    loadError.value = null
    trackerError.value = null
    selectedKey.value = null
    menuKey.value = null
    lastSyncedAt.value = null
    branchLinks.value = new Map()
    nextSyncAt.value = Date.now() + ISSUE_SYNC_INTERVAL_MS
    clearSyncTimer()
    if (path === null) {
      trackerRequest.value += 1
      mentionRequest.value += 1
      trackerIssues.value = []
      trackerLoading.value = false
      state.value = { kind: 'unavailable', scope: 'repository', message: copy.noRepository }
      publishIssueIntakeUnavailable(null, copy.noRepository)
      return
    }
    state.value = { kind: 'loading' }
    trackerIssues.value = []
    trackerOffsets.value = new Map()
    trackerPages.value = new Map()
    mentioned.value = new Set()
    void loadTrackers(path, owner)
    if (!isRemoteRepository(path)) void loadMentions(path, owner)
    try {
      const link = await resolveRepositoryIssueProviderLink(path, () => owner === generation.value)
      if (owner !== generation.value) return
      if (link.kind !== 'connected') {
        if (link.kind === 'credentialStoreUnavailable') {
          credentialStoreUnavailable()
          return
        }
        if (link.kind === 'unavailable') {
          unavailableRepository(undefined, { ...link, message: link.scope === 'remoteSession' ? copy.remoteSessionUnavailable : copy.unavailable })
          return
        }
        if (link.kind === 'authorization') { unavailableRepository(undefined, link); return }
        state.value = link
        if (link.kind === 'noProvider') publishIssueLink(path, copy.noRemote)
        if (link.kind === 'notLinked') publishIssueLink(path, copy[link.reason])
        if (link.kind === 'ambiguousRepositories') publishIssueLink(path, copy.ambiguous)
        if (link.kind === 'error' && link.publishedBy !== 'providers') failure(path, false, link)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
        return
      }
      const mapped = await commands.mapLinkedProviderRepository(
        link.connectionId, link.repository.providerAccountId, link.repository.fullPath, link.linkedRemoteId ?? null,
      )
      if (owner !== generation.value) return
      if (mapped.status === 'error') {
        if (isCredentialPending(ipcErrorCode(mapped.error))) { credentialStoreUnavailable(); return }
        if (classifyProviderRepositoryError(mapped.error) === 'unavailable') { unavailableRepository(mapped.error); return }
        state.value = { kind: 'error', message: copy.loadFailed }
        failure(path, false, mapped.error)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
        return
      }
      context.setRepository(mapped.data.repository)
      const account = useProvidersStore().accounts.find(account => account.connectionId === link.connectionId)
      providerSource.value = account?.kind === 'gitLab' ? ISSUE_SOURCE_IDS.gitlab : ISSUE_SOURCE_IDS.github
      providerLogin.value = account?.login ?? null
      state.value = { kind: 'ready' }
      await loadPage(null, owner)
      if (owner === generation.value && isRemoteRepository(path)) void loadMentions(path, owner)
    } catch (error) {
      if (owner === generation.value) {
        if (isCredentialPending(ipcErrorCode(error))) { credentialStoreUnavailable(); return }
        if (classifyProviderRepositoryError(error) === 'unavailable') { unavailableRepository(error); return }
        state.value = { kind: 'error', message: copy.loadFailed }
        failure(path, false, error)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
      }
    }
  }

  function trackerFailure(path: string, connectionId: string, reason?: TrackerIssueListFailure, automatic = false,
    operation: 'list' | 'lookup' = 'list', issueId = '', toast = true): void {
    const detail = reason === undefined ? copy.connectionUnavailable : trackerFailureDetail(reason)
    const key = operation === 'list' ? trackerIssueToastKey(path, 'list')
      : `${trackerIssueToastKey(path, connectionId)}:mention:${issueId}`
    const identity = { kind: 'issues' as const,
      subject: JSON.stringify([path, TRACKER_MESSAGE_IDENTITY[operation], connectionId, issueId]) }
    trackerError.value = detail
    if (typeof reason === 'object' && 'rateLimited' in reason) {
      nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + reason.rateLimited.retryAfterSeconds * MILLISECONDS_PER_SECOND)
    } else nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
    scheduleSync()
    if (automatic) background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues,
      identityKey: operation === 'lookup' ? JSON.stringify([path, connectionId, issueId]) : JSON.stringify([path, connectionId]) },
    copy.trackerFailed, { available: () => operation === 'lookup' ? canRetryMention(path) : path === props.repoPath,
      run: () => { if (operation === 'lookup') void loadMentionedIssues(path, generation.value, true, `${connectionId}:${issueId}`)
        else void loadTrackers(path, generation.value, false, true) } }, false, undefined, toast, key)
    if (messages.items.some(item => item.identity.kind === identity.kind
      && item.identity.subject === identity.subject && item.detail !== detail)) messages.dismissIdentity(identity)
    if (messages.items.some(item => item.identity.kind === identity.kind
      && item.identity.subject === identity.subject && item.detail === detail)) return
    messages.add({ key, identity,
      severity: 'error', source: copy.title,
      text: copy.trackerFailed, detail,
      action: { label: BACKGROUND_TASK_COPY.retry,
        identity: operation === 'list' ? trackerIssueToastKey(path, 'list')
          : `${trackerIssueToastKey(path, connectionId)}:mention:${issueId}`,
        disabled: () => operation === 'lookup' ? !canRetryMention(path) : path !== props.repoPath,
        run: async () => { if (operation === 'lookup') await loadMentionedIssues(path, generation.value, false, `${connectionId}:${issueId}`)
          else await loadTrackers(path, generation.value, false, true) } } }, { toast: !automatic || toast })
  }

  type MentionLookup = { kind: 'provider'; number: number; key: string }
    | { kind: 'tracker'; connectionId: string; issueId: string; key: string }

  async function loadMentionedIssues(path: string, owner: number, automatic = false, retryKey?: string): Promise<void> {
    const requestId = ++issueLookupRequest.value
    if ((filter.value !== ISSUE_FILTER_IDS.mentioned && issueState.value !== ISSUE_STATE_IDS.closed) || !mentionsReady.value || !providerListReady.value || !trackerListReady.value) return
    const target = context.getRepository()
    const pending: MentionLookup[] = []
    for (const reference of mentioned.value) {
      if (reference.includes('#')) {
        const marker = reference.lastIndexOf('#')
        if (target === null || !referenceMatchesRepository(marker === 0 ? null : reference.slice(0, marker), target.fullPath)) continue
        const number = Number(reference.slice(marker + 1))
        if (!Number.isSafeInteger(number) || number < 1 || issues.value.some(issue => issue.number === number) || mentionedProviderIssues.value.has(number)) continue
        const key = `provider:${number}`
        if (retryKey !== undefined && retryKey !== key) continue
        if ((lookupFailures.value.has(key) && retryKey !== key) || pending.some(lookup => lookup.key === key)) continue
        pending.push({ kind: 'provider', number, key })
        continue
      }
      const prefix = reference.slice(0, reference.lastIndexOf('-'))
      for (const binding of trackerBindings.value) {
        if (!binding.prefixes.includes(prefix)) continue
        const key = `${binding.connectionId}:${reference}`
        if (retryKey !== undefined && retryKey !== key) continue
        if (trackerIssues.value.some(issue => issue.connectionId === binding.connectionId && issue.issueId === reference)
          || mentionedTrackerIssues.value.has(key) || (lookupFailures.value.has(key) && retryKey !== key)
          || pending.some(lookup => lookup.key === key)) continue
        pending.push({ kind: 'tracker', connectionId: binding.connectionId, issueId: reference, key })
      }
    }
    if (pending.length > ISSUE_MENTION_LOOKUP_LIMIT) {
      failure(path, automatic, undefined, 'lookup', ISSUE_LOOKUP_LIMIT_IDENTITY)
    }
    const selected = pending.slice(0, ISSUE_MENTION_LOOKUP_LIMIT)
    const results = await Promise.allSettled(selected.map(async lookup => {
      if (lookup.kind === 'provider') {
        if (target === null) throw new Error(copy.providerUnavailable)
        return { kind: 'provider' as const, lookup, result: await retryBusyUntilCurrent(
          () => useProvidersStore().getIssue(target, lookup.number),
          () => owner === generation.value && requestId === issueLookupRequest.value && canRetryMention(path)) }
      }
      return { kind: 'tracker' as const, lookup, result: await retryBusyUntilCurrent(
        () => commands.getIssueTrackerPreview(path, lookup.connectionId, lookup.issueId),
        () => owner === generation.value && requestId === issueLookupRequest.value && canRetryMention(path)) }
    }))
    if (owner !== generation.value || requestId !== issueLookupRequest.value || (filter.value !== ISSUE_FILTER_IDS.mentioned && issueState.value !== ISSUE_STATE_IDS.closed)) return
    if (results.some(settled => settled.status === 'rejected'
      ? isCredentialPending(ipcErrorCode(settled.reason))
      : settled.value.result.status === 'error'
        && isCredentialPending(ipcErrorCode(settled.value.result.error)))) {
      credentialStoreUnavailable()
      return
    }
    const providerFound = new Map(mentionedProviderIssues.value)
    const trackerFound = new Map(mentionedTrackerIssues.value)
    const failures = new Map(lookupFailures.value)
    for (const [index, settled] of results.entries()) {
      if (settled.status === 'rejected') {
        const attempted = selected[index]
        if (attempted === undefined) continue
        failures.set(attempted.key, attempted.kind === 'provider' ? copy.providerUnavailable : copy.connectionUnavailable)
        if (attempted.kind === 'provider') failure(path, automatic, undefined, 'lookup', attempted.key)
        else trackerFailure(path, attempted.connectionId, undefined, automatic, 'lookup', attempted.issueId)
        continue
      }
      const resolved = settled.value
      if (resolved.kind === 'provider') {
        const { lookup } = resolved
        if (resolved.result.status === 'ok' && resolved.result.data.number === lookup.number) {
          providerFound.set(lookup.number, resolved.result.data)
          failures.delete(lookup.key)
          messages.dismissKey(`repository-issues:lookup:${path}:${lookup.key}`)
          background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.linkedIssues,
            identityKey: JSON.stringify([path, lookup.key]) })
        } else {
          failures.set(lookup.key, copy.providerUnavailable)
          failure(path, automatic, undefined, 'lookup', lookup.key)
        }
        continue
      }
      const { lookup } = resolved
      if (resolved.result.status === 'error') {
        failures.set(lookup.key, copy.connectionUnavailable)
        trackerFailure(path, lookup.connectionId, undefined, automatic, 'lookup', lookup.issueId)
        continue
      }
      const outcome = resolved.result.data
      const identity = outcome.kind === 'found' ? outcome.issue : outcome
      if (identity.connectionId !== lookup.connectionId || identity.issueId !== lookup.issueId) {
        failures.set(lookup.key, copy.invalidResponse)
        trackerFailure(path, lookup.connectionId, 'invalidResponse', automatic, 'lookup', lookup.issueId)
      } else if (outcome.kind === 'found') {
        trackerFound.set(lookup.key, outcome.issue)
        failures.delete(lookup.key)
        messages.dismissIdentity({ kind: 'issues', subject: JSON.stringify([path, TRACKER_MESSAGE_IDENTITY.lookup, lookup.connectionId, lookup.issueId]) })
        background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues,
          identityKey: JSON.stringify([path, lookup.connectionId, lookup.issueId]) })
      } else {
        const detail = outcome.kind === 'notFound' ? copy.issueNotFound
          : outcome.kind === 'signInRequired' ? copy.signInRequired : trackerFailureDetail(outcome.reason)
        failures.set(lookup.key, detail)
        if (automatic) {
          trackerError.value = detail
          background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues,
            identityKey: JSON.stringify([path, lookup.connectionId, lookup.issueId]) }, copy.trackerFailed,
          { available: () => canRetryMention(path),
            run: () => { void loadMentionedIssues(path, generation.value, true, lookup.key) } })
        }
        else messages.add({ key: `${trackerIssueToastKey(path, lookup.connectionId)}:mention:${lookup.issueId}`,
          identity: { kind: 'issues', subject: JSON.stringify([path, TRACKER_MESSAGE_IDENTITY.lookup, lookup.connectionId, lookup.issueId]) },
          severity: 'error', source: copy.title, text: copy.trackerFailed, detail,
          action: { label: BACKGROUND_TASK_COPY.retry,
            identity: `${trackerIssueToastKey(path, lookup.connectionId)}:mention:${lookup.issueId}`,
            disabled: () => !canRetryMention(path),
            run: async () => { await loadMentionedIssues(path, generation.value, false, lookup.key) } } })
      }
    }
    if (retryKey === undefined && pending.length <= ISSUE_MENTION_LOOKUP_LIMIT) {
      messages.dismissKey(`repository-issues:lookup:${path}:${ISSUE_LOOKUP_LIMIT_IDENTITY}`)
      background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.linkedIssues,
        identityKey: JSON.stringify([path, ISSUE_LOOKUP_LIMIT_IDENTITY]) })
    }
    mentionedProviderIssues.value = providerFound
    mentionedTrackerIssues.value = trackerFound
    lookupFailures.value = failures
  }

  async function loadTrackers(path: string, owner: number, more = false, refresh = false, automatic = false): Promise<void> {
    abandonPendingTracker()
    const requestId = ++trackerRequest.value
    if (isRemoteRepository(path)) {
      trackerBindings.value = []
      trackerIssues.value = []
      trackerLoading.value = false
      trackerListReady.value = true
      void loadMentionedIssues(path, owner, automatic)
      return
    }
    const assigned = filter.value === ISSUE_FILTER_IDS.assigned
    trackerLoading.value = true
    trackerError.value = null
    const taskId = background.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'issues', repoPath: path, subject: automatic ? copy.trackerIssues : copy.trackerLoading, identityKey: path })
    let failed = false
    let credentialUnavailable = false
    let unavailable = false
    if (!more) {
      trackerListReady.value = false
      if (!refresh) trackerIssues.value = []
      if (!automatic) {
        trackerOffsets.value = new Map()
        trackerPages.value = new Map()
      }
    }
    try {
      const [connections, bindings] = await Promise.all([
        retryBusyUntilCurrent(() => useIssueTrackerStore().listConnections(),
          () => owner === generation.value && requestId === trackerRequest.value && path === props.repoPath),
        retryBusyUntilCurrent(() => commands.getIssueTrackerBindings(path, refresh),
          () => owner === generation.value && requestId === trackerRequest.value && path === props.repoPath),
      ])
      if (owner !== generation.value || requestId !== trackerRequest.value) return
      if ((connections.status === 'error' && isCredentialPending(ipcErrorCode(connections.error)))
        || (bindings.status === 'error' && isCredentialPending(ipcErrorCode(bindings.error)))) {
        credentialUnavailable = true
        credentialStoreUnavailable()
        return
      }
      if (connections.status === 'error') {
        failed = true
        trackerFailure(path, 'connections', undefined, automatic)
        return
      }
      messages.dismissIdentity({ kind: 'issues', subject: JSON.stringify([path, TRACKER_MESSAGE_IDENTITY.list, 'connections', '']) })
      background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues,
        identityKey: JSON.stringify([path, 'connections']) })
      if (bindings.status === 'error') {
        unavailable = isUnavailableRepositoryError(bindings.error)
        if (unavailable) unavailableRepository(bindings.error)
        else { failed = true; trackerFailure(path, 'bindings', undefined, automatic) }
        return
      }
      messages.dismissIdentity({ kind: 'issues', subject: JSON.stringify([path, TRACKER_MESSAGE_IDENTITY.list, 'bindings', '']) })
      background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues,
        identityKey: JSON.stringify([path, 'bindings']) })
      trackerHosts.value = new Map(connections.data.map(connection => [connection.connectionId, new URL(connection.baseUrl).host]))
      trackerSources.value = new Map(connections.data.map(connection => [connection.connectionId,
        connection.source === 'jira' ? ISSUE_SOURCE_IDS.jira : ISSUE_SOURCE_IDS.youtrack]))
      const connected = new Set(connections.data.map(connection => connection.connectionId))
      trackerBindings.value = bindings.data.bindings.filter(binding => connected.has(binding.connectionId))
      const reportedFailures = new Map<string, TrackerIssueListFailure | undefined>()
      const failedProjects = new Set<string>()
      const reportFailure = (connectionId: string, reason?: TrackerIssueListFailure): void => {
        if (reportedFailures.has(connectionId)) return
        reportedFailures.set(connectionId, reason)
        failed = true
      }
      for (const lookup of bindings.data.lookupFailures) {
        if (connected.has(lookup.connectionId)) {
          failedProjects.add(`${lookup.connectionId}:${lookup.projectKey}`)
          reportFailure(lookup.connectionId, lookup.reason)
        }
      }
      const requests = bindings.data.bindings.filter(binding => connected.has(binding.connectionId))
        .flatMap(binding => binding.prefixes.map(prefix => ({ connectionId: binding.connectionId, prefix, key: `${binding.connectionId}:${prefix}` })))
        .flatMap(request => {
          if (more) {
            const offset = trackerOffsets.value.get(request.key)
            return offset === undefined || offset === null ? [] : [{ ...request, offset }]
          }
          return (automatic && refresh ? trackerPages.value.get(request.key) ?? [ISSUE_TRACKER_FIRST_OFFSET] : [ISSUE_TRACKER_FIRST_OFFSET])
            .map(offset => ({ ...request, offset }))
        })
      const results = await Promise.allSettled(requests.map(async request => ({ request,
        result: await retryBusyUntilCurrent(() => assigned
          ? commands.listAssignedIssueTrackerIssues(path, request.connectionId, request.prefix, request.offset)
          : commands.listOpenIssueTrackerIssues(path, request.connectionId, request.prefix, request.offset),
        () => owner === generation.value && requestId === trackerRequest.value && path === props.repoPath),
      })))
      if (owner !== generation.value || requestId !== trackerRequest.value) return
      if (results.some(settled => settled.status === 'rejected'
        ? isCredentialPending(ipcErrorCode(settled.reason))
        : settled.value.result.status === 'error'
          && isCredentialPending(ipcErrorCode(settled.value.result.error)))) {
        credentialUnavailable = true
        credentialStoreUnavailable()
        return
      }
      const found = new Map<string, TrackerIssuePreview>((more ? trackerIssues.value : []).map(issue => [`${issue.connectionId}:${issue.issueId}`, issue] as const))
      const offsets = new Map(trackerOffsets.value)
      const pages = new Map(trackerPages.value)
      let hasFreshResult = false
      for (const [index, settled] of results.entries()) {
        const request = requests[index]
        if (request === undefined) continue
        if (settled.status === 'rejected') { failedProjects.add(request.key); reportFailure(request.connectionId); continue }
        const outcome = settled.value.result
        if (outcome.status === 'error') {
          failedProjects.add(request.key)
          reportFailure(request.connectionId)
          continue
        }
        for (const failure of outcome.data.lookupFailures) {
          failedProjects.add(`${failure.connectionId}:${failure.projectKey}`)
          reportFailure(failure.connectionId, failure.reason)
        }
        if (outcome.data.kind === 'fresh' || outcome.data.kind === 'stale') {
          for (const issue of outcome.data.issues) found.set(`${issue.connectionId}:${issue.issueId}`, issue)
          if (outcome.data.kind === 'fresh') {
            hasFreshResult = true
            offsets.set(request.key, outcome.data.nextOffset)
            const loaded = request.offset === ISSUE_TRACKER_FIRST_OFFSET ? [ISSUE_TRACKER_FIRST_OFFSET] : pages.get(request.key) ?? [ISSUE_TRACKER_FIRST_OFFSET]
            pages.set(request.key, loaded.includes(request.offset) ? loaded : [...loaded, request.offset])
          }
        }
        if (outcome.data.kind === 'stale' || outcome.data.kind === 'unavailable') {
          failedProjects.add(request.key)
          reportFailure(request.connectionId, outcome.data.reason)
        }
      }
      if (refresh) {
        for (const issue of trackerIssues.value) {
          if (failedProjects.has(`${issue.connectionId}:${issue.project.key}`) && !found.has(`${issue.connectionId}:${issue.issueId}`)) {
            found.set(`${issue.connectionId}:${issue.issueId}`, issue)
          }
        }
      }
      trackerIssues.value = [...found.values()]
      trackerOffsets.value = offsets
      trackerPages.value = pages
      for (const connectionId of connected) {
        if (!reportedFailures.has(connectionId)) {
          messages.dismissIdentity({ kind: 'issues', subject: JSON.stringify([path, TRACKER_MESSAGE_IDENTITY.list, connectionId, '']) })
          background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues,
            identityKey: JSON.stringify([path, connectionId]) })
        }
      }
      for (const [connectionId, reason] of reportedFailures) {
        trackerFailure(path, connectionId, reason, automatic, 'list', '', !hasFreshResult)
      }
      if (!failed) {
        messages.dismissKey(trackerIssueToastKey(path, 'list'))
        lastSyncedAt.value = Date.now()
        nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_INTERVAL_MS)
        scheduleSync()
      }
    } catch (error) {
      if (owner === generation.value && requestId === trackerRequest.value) {
        if (isCredentialPending(ipcErrorCode(error))) { credentialUnavailable = true; credentialStoreUnavailable(); return }
        if (isUnavailableRepositoryError(error)) { unavailable = true; unavailableRepository(error) }
        else { failed = true; trackerFailure(path, 'connections', undefined, automatic) }
      }
    } finally {
      if (credentialUnavailable && !unavailable && path === props.repoPath && requestId === trackerRequest.value) {
        background.wait(taskId)
        background.reveal(taskId)
        pendingTrackerTask = taskId
      } else if (owner !== generation.value || requestId !== trackerRequest.value || unavailable) background.abandon(taskId)
      else if (failed && automatic) background.abandon(taskId)
      else if (failed) background.fail(taskId, copy.trackerFailed, {
        available: () => owner === generation.value && path === props.repoPath,
        run: () => { void loadTrackers(path, generation.value, more, true) },
      }, false)
      else background.settle(taskId)
      if (owner === generation.value && requestId === trackerRequest.value) {
        trackerLoading.value = false
        trackerListReady.value = true
        void loadMentionedIssues(path, owner, automatic)
      }
    }
  }

  async function loadMentions(path: string, owner: number, automatic = false): Promise<void> {
    const requestId = ++mentionRequest.value
    try {
      const branches = await retryBusyUntilCurrent(() => commands.listBranches(path),
        () => owner === generation.value && requestId === mentionRequest.value)
      if (owner !== generation.value || requestId !== mentionRequest.value) return
      if (branches.status === 'error') {
        const unavailable = isRemoteRepository(path)
          ? isUnavailableRemoteSessionError(branches.error)
          : isUnavailableRepositoryError(branches.error)
        if (unavailable) unavailableRepository(branches.error)
        else failure(path, automatic, branches.error, 'branches')
        return
      }
      const references = new Set<string>()
      const links = new Map<string, string[]>()
      for (const branch of branches.data) {
        if (branch.kind !== 'localBranch' && branch.kind !== 'remoteBranch') continue
        for (const reference of parseBranchIssueReferences(branch)) {
          if (reference.kind === 'mergeRequest') continue
          const id = reference.repository === null ? reference.issueId : `${reference.repository.toLowerCase()}${reference.issueId}`
          references.add(id)
          const names = links.get(id) ?? []
          if (!names.includes(branch.name)) links.set(id, [...names, branch.name])
        }
      }
      mentioned.value = references
      branchLinks.value = links
      mentionsReady.value = true
      messages.dismissKey(`repository-issues:branches:${path}:`)
      background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.branches, identityKey: path })
      void loadMentionedIssues(path, owner, automatic)
    } catch (error) {
      const unavailable = isRemoteRepository(path)
        ? isUnavailableRemoteSessionError(error) : isUnavailableRepositoryError(error)
      if (owner === generation.value && requestId === mentionRequest.value) {
        if (unavailable) unavailableRepository(error)
        else failure(path, automatic, error, 'branches')
      }
    }
  }

  async function loadPage(pageCursor: string | null, owner = generation.value, navigation: Navigation = 'initial', automatic = false): Promise<void> {
    const target = context.getRepository()
    const path = props.repoPath
    if (target === null || path === null || loading.value) return
    const requestId = ++providerRequest.value
    const sourceCursor = cursor.value
    const requestedState = issueState.value === ISSUE_STATE_IDS.closed ? ISSUE_STATE_IDS.closed : ISSUE_STATE_IDS.open
    loading.value = true
    loadError.value = null
    let retryCause = credentialCauseForCode(undefined)
    const retry: BackgroundTaskRetry = {
      available: () => path === props.repoPath && context.getRepository() === target
        && cursor.value === sourceCursor && issueState.value === requestedState,
      run: () => {
        const reload = () => loadPage(pageCursor, generation.value, navigation)
        if (retryCause !== null) void retryCredentialStore(reload).catch(error => failure(path, true, error))
        else void reload()
      },
      label: BACKGROUND_TASK_COPY.retry,
    }
    const failedOutcome = (reason: unknown) => {
      const code = ipcErrorCode(reason)
      retryCause = credentialCauseForCode(code)
      retry.label = retryCause?.label ?? BACKGROUND_TASK_COPY.retry
      return taskFailed(retryCause?.text ?? `${copy.loadFailed} ${providerFailureDetail(reason)}`, code)
    }
    try {
      const result = await background.track(
        { phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'issues', repoPath: path, subject: target.fullPath, identityKey: path },
        async () => {
          try {
            return await retryBusyUntilCurrent(() => commands.listProviderIssues(target, pageCursor, requestedState),
              () => owner === generation.value && requestId === providerRequest.value && path === props.repoPath
                && context.getRepository() === target && issueState.value === requestedState)
          } catch (reason: unknown) {
            if (reason === ISSUE_READ_SUPERSEDED) return null
            throw reason
          }
        },
        {
          publishMessage: automatic,
          toast: automatic,
          outcome: response => response === null || owner !== generation.value || requestId !== providerRequest.value || path !== props.repoPath
            || response.status === 'error' && (isCredentialPending(ipcErrorCode(response.error))
               || classifyProviderRepositoryError(response.error) === 'unavailable') ? TASK_ABANDONED
            : response.status === 'error' ? failedOutcome(response.error) : TASK_SETTLED,
          failure: failedOutcome,
          retry,
        },
      )
      if (result === null || owner !== generation.value || requestId !== providerRequest.value || path !== props.repoPath) return
      if (result.status === 'error') {
        if (isCredentialPending(ipcErrorCode(result.error))) { credentialStoreUnavailable(); return }
        if (isUnavailableRepositoryError(result.error)) { unavailableRepository(result.error); return }
        loadError.value = retryCause?.text ?? copy.loadFailed
        nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
        scheduleSync()
        if (!automatic) failure(path, false, result.error, 'provider', '', true)
        return
      }
      issues.value = result.data.items
      messages.dismissKey(`repository-issues:${path}`)
      background.resolveFailure({ kind: 'issues', repoPath: path, subject: copy.title, identityKey: path })
      lastSyncedAt.value = Date.now()
      nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_INTERVAL_MS)
      scheduleSync()
      nextCursor.value = result.data.nextCursor
      cursor.value = pageCursor
      if (navigation === 'refresh' || navigation === 'state') history.value = []
      if (navigation === 'next') history.value.push(sourceCursor)
      if (navigation === 'previous') history.value.pop()
    } catch (error) {
      if (owner === generation.value && requestId === providerRequest.value && path === props.repoPath) {
        if (isCredentialPending(ipcErrorCode(error))) { credentialStoreUnavailable(); return }
        if (isUnavailableRepositoryError(error)) { unavailableRepository(error); return }
        loadError.value = retryCause?.text ?? copy.loadFailed
        nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
        scheduleSync()
        if (!automatic) failure(path, false, error, 'provider', '', true)
      }
    } finally {
      if (owner === generation.value && requestId === providerRequest.value) {
        loading.value = false
        providerListReady.value = true
        void loadMentionedIssues(path, owner, automatic)
      }
    }
  }

  return { resolve, unavailableRepository, failure, stopTrackerNotice, abandonPendingTracker,
    loadMentionedIssues, loadTrackers, loadMentions, loadPage }
}
return { create, trackerDetail, createWorkBranch, openProviderIssue, openTrackerIssue }
})
