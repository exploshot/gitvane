import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { defineStore } from 'pinia'
import { type Ref, watch } from 'vue';
import { commands } from '@/api/ipcCommands';
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore';
import { ISSUE_FILTER_IDS, ISSUE_MENTION_LOOKUP_LIMIT, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, ISSUE_SYNC_FAILURE_BACKOFF_MS, ISSUE_SYNC_INTERVAL_MS, ISSUE_TRACKER_FIRST_OFFSET, REPOSITORY_ISSUES_COPY as copy, trackerIssueToastKey } from '@/constants/repositoryIssues';
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks';
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks';
import { useProvidersStore } from '@/stores/providers';
import { useMessagesStore } from '@/stores/messages';
import { useIssueTrackerStore } from '@/stores/issueTracker';
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents';
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink';
import { issueWorkBranchName, parseBranchIssueReferences, referenceMatchesRepository } from '@/composables/issueReferences';
import { isRepositoryAuthorizationError, isUnavailableRemoteSessionError, isUnavailableRepositoryError, trackerFailureDetail } from '@/composables/issueErrors';
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors';
import { REVIEW_RATE_LIMIT_PATTERN, REVIEW_RATE_LIMIT_RETRY_PATTERN } from '@/constants/reviewTabs';
import { ipcErrorCode } from '@/utils/ipcError';
import { ISSUE_WORK_START_POINT, ISSUE_WORK_SLUG_MAX_LENGTH, ISSUE_WORK_EMPTY_SLUG } from '@/constants/repositoryIssues';
import type { ProviderIssue, ProviderRepository, RepositoryTrackerBinding, TrackerIssuePreview, TrackerIssueListFailure } from '@/types/generated/bindings';
import type { IssueIntakeState, IssueDetailState } from '@/composables/useIssueIntake';


type Navigation = 'initial' | 'refresh' | 'sync' | 'state' | 'next' | 'previous'
type ProviderIssueFailure = { kind: 'rateLimited'; retryAt: number | null } | { kind: 'unavailable' }

function publishIssueLink(path: string, message: string): void {
  useMessagesStore().add({ key: `repository-issues:link:${path}`,
    identity: { kind: 'repository-provider-link', subject: path }, severity: 'warning',
    source: copy.title, text: message })
}

function publishIssueBranch(path: string, outcome: 'invalid' | 'failed' | 'created'): void {
  useMessagesStore().add({ key: `issue-branch:${path}`, severity: outcome === 'created' ? 'info' : 'error',
    source: copy.title, text: outcome === 'created' ? copy.branchCreated : copy.branchFailed,
    detail: outcome === 'invalid' ? copy.invalidIssueId : undefined })
}

function publishIssueOpenFailure(): void {
  useMessagesStore().add({ key: 'repository-issue-open', severity: 'error',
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
  if (branchName === null) { publishIssueBranch(path, 'invalid'); return null }
  try {
    const result = await commands.createBranch(path, { branchName, startPoint: ISSUE_WORK_START_POINT })
    if (!current()) return null
    publishIssueBranch(path, result.status === 'error' ? 'failed' : 'created')
    return result.status === 'ok' ? branchName : null
  } catch {
    if (current()) publishIssueBranch(path, 'failed')
    return null
  }
}

async function openProviderIssue(target: ProviderRepository, number: number): Promise<void> {
  try {
    const result = await commands.openProviderIssueInBrowser(target, number)
    if (result.status === 'error') publishIssueOpenFailure()
  } catch {
    publishIssueOpenFailure()
  }
}

async function openTrackerIssue(path: string, connectionId: string, issueId: string): Promise<void> {
  try {
    const result = await commands.openIssueTrackerIssue(path, connectionId, issueId)
    if (result.status === 'error') publishIssueOpenFailure()
  } catch {
    publishIssueOpenFailure()
  }
}

async function trackerDetail(path: string, connectionId: string, issueId: string, isCurrent: () => boolean): Promise<
  { kind: 'stale' } | { kind: 'unavailableRepository'; reason: unknown }
  | { kind: 'failed'; reason: string; code: string | null } | { kind: 'ready'; issue: TrackerIssuePreview }> {
  const fail = (reason: string, code: string | null) => {
    useMessagesStore().add({ key: JSON.stringify(['issue-detail', path, connectionId, issueId]),
      failure: { kind: 'issues', repository: path, provider: connectionId, code: code ?? undefined },
      severity: 'error', source: copy.title, text: reason })
    return { kind: 'failed' as const, reason, code }
  }
  try {
    const result = await commands.getIssueTrackerPreview(path, connectionId, issueId)
    if (!isCurrent()) return { kind: 'stale' }
    if (result.status === 'error') {
      if (classifyProviderRepositoryError(result.error) === 'unavailable') return { kind: 'unavailableRepository', reason: result.error }
      return fail(copy.connectionUnavailable, ipcErrorCode(result.error) ?? null)
    }
    const outcome = result.data
    const identity = outcome.kind === 'found' ? outcome.issue : outcome
    if (identity.connectionId !== connectionId || identity.issueId !== issueId) return fail(copy.invalidResponse, null)
    if (outcome.kind === 'found') return { kind: 'ready', issue: outcome.issue }
    return fail(outcome.kind === 'notFound' ? copy.issueNotFound
      : outcome.kind === 'signInRequired' ? copy.signInRequired : trackerFailureDetail(outcome.reason), null)
  } catch (error) {
    if (!isCurrent()) return { kind: 'stale' }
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
  function failure(path: string, automatic = false, reason?: unknown): void {
    if (automatic) {
      loadError.value = copy.loadFailed
      background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.branches, identityKey: path }, copy.loadFailed, null, true, ipcErrorCode(reason))
    } else messages.add({ key: `repository-issues:${path}`, failure: { kind: 'issues', repository: path, code: ipcErrorCode(reason) },
      severity: 'error', source: copy.title, text: copy.loadFailed, detail: providerFailureDetail(reason) })
  }

  function credentialStoreUnavailable(account: string): void {
    state.value = { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable, code: CREDENTIAL_STORE_UNAVAILABLE_CODE }
    messages.add({ key: `credential-store:${account}`, failure: { kind: 'issues', code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: account },
      severity: 'error', source: copy.title, text: CREDENTIAL_STORE_COPY.unavailable })
  }

  function unavailableRepository(error?: unknown, stateOverride?: IssueIntakeState): void {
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
      const link = await resolveRepositoryIssueProviderLink(path)
      if (owner !== generation.value) return
      if (link.kind !== 'connected') {
        if (link.kind === 'credentialStoreUnavailable') {
          if (link.publishedBy === 'providers') state.value = link
          else credentialStoreUnavailable('provider')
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
        if (ipcErrorCode(mapped.error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialStoreUnavailable(link.connectionId); return }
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
        if (ipcErrorCode(error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialStoreUnavailable('provider'); return }
        if (classifyProviderRepositoryError(error) === 'unavailable') { unavailableRepository(error); return }
        state.value = { kind: 'error', message: copy.loadFailed }
        failure(path, false, error)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
      }
    }
  }

  function trackerFailure(path: string, connectionId: string, reason?: TrackerIssueListFailure, automatic = false): void {
    trackerError.value = reason === undefined ? copy.connectionUnavailable : trackerFailureDetail(reason)
    if (typeof reason === 'object' && 'rateLimited' in reason) {
      nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + reason.rateLimited.retryAfterSeconds * MILLISECONDS_PER_SECOND)
    } else nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
    scheduleSync()
    if (automatic) background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues, identityKey: path }, copy.trackerFailed, null)
    if (!automatic) messages.add({ key: trackerIssueToastKey(path, connectionId), severity: 'error', source: copy.title,
      text: copy.trackerFailed, detail: reason === undefined ? copy.connectionUnavailable : trackerFailureDetail(reason) })
  }

  type MentionLookup = { kind: 'provider'; number: number; key: string }
    | { kind: 'tracker'; connectionId: string; issueId: string; key: string }

  async function loadMentionedIssues(path: string, owner: number, automatic = false): Promise<void> {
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
        if (!lookupFailures.value.has(key) && !pending.some(lookup => lookup.key === key)) pending.push({ kind: 'provider', number, key })
        continue
      }
      const prefix = reference.slice(0, reference.lastIndexOf('-'))
      for (const binding of trackerBindings.value) {
        if (!binding.prefixes.includes(prefix)) continue
        const key = `${binding.connectionId}:${reference}`
        if (trackerIssues.value.some(issue => issue.connectionId === binding.connectionId && issue.issueId === reference)
          || mentionedTrackerIssues.value.has(key) || lookupFailures.value.has(key) || pending.some(lookup => lookup.key === key)) continue
        pending.push({ kind: 'tracker', connectionId: binding.connectionId, issueId: reference, key })
      }
    }
    if (pending.length > ISSUE_MENTION_LOOKUP_LIMIT) {
      if (automatic) failure(path, true)
      else messages.add({ key: `repository-issues:mentions:${path}`, severity: 'error', source: copy.title,
        text: copy.loadFailed, detail: copy.mentionLimit })
    }
    const selected = pending.slice(0, ISSUE_MENTION_LOOKUP_LIMIT)
    const results = await Promise.allSettled(selected.map(async lookup => {
      if (lookup.kind === 'provider') {
        if (target === null) throw new Error(copy.providerUnavailable)
        return { kind: 'provider' as const, lookup, result: await useProvidersStore().getIssue(target, lookup.number) }
      }
      return { kind: 'tracker' as const, lookup, result: await commands.getIssueTrackerPreview(path, lookup.connectionId, lookup.issueId) }
    }))
    if (owner !== generation.value || requestId !== issueLookupRequest.value || (filter.value !== ISSUE_FILTER_IDS.mentioned && issueState.value !== ISSUE_STATE_IDS.closed)) return
    const providerFound = new Map(mentionedProviderIssues.value)
    const trackerFound = new Map(mentionedTrackerIssues.value)
    const failures = new Map(lookupFailures.value)
    for (const [index, settled] of results.entries()) {
      if (settled.status === 'rejected') {
        const attempted = selected[index]
        if (attempted === undefined) continue
        failures.set(attempted.key, attempted.kind === 'provider' ? copy.providerUnavailable : copy.connectionUnavailable)
        if (attempted.kind === 'provider') failure(path, automatic)
        else trackerFailure(path, attempted.connectionId, undefined, automatic)
        continue
      }
      const resolved = settled.value
      if (resolved.kind === 'provider') {
        const { lookup } = resolved
        if (resolved.result.status === 'ok' && resolved.result.data.number === lookup.number) {
          providerFound.set(lookup.number, resolved.result.data)
        } else {
          failures.set(lookup.key, copy.providerUnavailable)
          failure(path, automatic)
        }
        continue
      }
      const { lookup } = resolved
      if (resolved.result.status === 'error') {
        failures.set(lookup.key, copy.connectionUnavailable)
        trackerFailure(path, lookup.connectionId, undefined, automatic)
        continue
      }
      const outcome = resolved.result.data
      const identity = outcome.kind === 'found' ? outcome.issue : outcome
      if (identity.connectionId !== lookup.connectionId || identity.issueId !== lookup.issueId) {
        failures.set(lookup.key, copy.invalidResponse)
        trackerFailure(path, lookup.connectionId, 'invalidResponse', automatic)
      } else if (outcome.kind === 'found') {
        trackerFound.set(lookup.key, outcome.issue)
      } else {
        const detail = outcome.kind === 'notFound' ? copy.issueNotFound
          : outcome.kind === 'signInRequired' ? copy.signInRequired : trackerFailureDetail(outcome.reason)
        failures.set(lookup.key, detail)
        if (automatic) {
          trackerError.value = detail
          background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.trackerIssues, identityKey: path }, copy.trackerFailed, null)
        }
        else messages.add({ key: trackerIssueToastKey(path, lookup.connectionId), severity: 'error', source: copy.title,
          text: copy.trackerFailed, detail })
      }
    }
    mentionedProviderIssues.value = providerFound
    mentionedTrackerIssues.value = trackerFound
    lookupFailures.value = failures
  }

  async function loadTrackers(path: string, owner: number, more = false, refresh = false, automatic = false): Promise<void> {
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
        useIssueTrackerStore().listConnections(), commands.getIssueTrackerBindings(path, refresh),
      ])
      if (owner !== generation.value || requestId !== trackerRequest.value) return
      if (connections.status === 'error') {
        if (ipcErrorCode(connections.error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialUnavailable = true; credentialStoreUnavailable('youtrack') }
        else { failed = true; trackerFailure(path, 'connections', undefined, automatic) }
        return
      }
      if (bindings.status === 'error') {
        if (ipcErrorCode(bindings.error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialUnavailable = true; credentialStoreUnavailable('youtrack'); return }
        unavailable = isUnavailableRepositoryError(bindings.error)
        if (unavailable) unavailableRepository(bindings.error)
        else { failed = true; trackerFailure(path, 'bindings', undefined, automatic) }
        return
      }
      trackerHosts.value = new Map(connections.data.map(connection => [connection.connectionId, new URL(connection.baseUrl).host]))
      trackerSources.value = new Map(connections.data.map(connection => [connection.connectionId,
        connection.source === 'jira' ? ISSUE_SOURCE_IDS.jira : ISSUE_SOURCE_IDS.youtrack]))
      const connected = new Set(connections.data.map(connection => connection.connectionId))
      trackerBindings.value = bindings.data.bindings.filter(binding => connected.has(binding.connectionId))
      const reportedFailures = new Set<string>()
      const failedProjects = new Set<string>()
      const reportFailure = (connectionId: string, reason?: TrackerIssueListFailure): void => {
        if (reportedFailures.has(connectionId)) return
        reportedFailures.add(connectionId)
        failed = true
        trackerFailure(path, connectionId, reason, automatic)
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
        result: await (assigned ? commands.listAssignedIssueTrackerIssues(path, request.connectionId, request.prefix, request.offset)
          : commands.listOpenIssueTrackerIssues(path, request.connectionId, request.prefix, request.offset)),
      })))
      if (owner !== generation.value || requestId !== trackerRequest.value) return
      const found = new Map<string, TrackerIssuePreview>((more ? trackerIssues.value : []).map(issue => [`${issue.connectionId}:${issue.issueId}`, issue] as const))
      const offsets = new Map(trackerOffsets.value)
      const pages = new Map(trackerPages.value)
      for (const [index, settled] of results.entries()) {
        const request = requests[index]
        if (request === undefined) continue
        if (settled.status === 'rejected') { failedProjects.add(request.key); reportFailure(request.connectionId); continue }
        const outcome = settled.value.result
        if (outcome.status === 'error') {
          if (ipcErrorCode(outcome.error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialUnavailable = true; credentialStoreUnavailable(request.connectionId) }
          else { failedProjects.add(request.key); reportFailure(request.connectionId) }
          continue
        }
        for (const failure of outcome.data.lookupFailures) {
          failedProjects.add(`${failure.connectionId}:${failure.projectKey}`)
          reportFailure(failure.connectionId, failure.reason)
        }
        if (outcome.data.kind === 'fresh' || outcome.data.kind === 'stale') {
          for (const issue of outcome.data.issues) found.set(`${issue.connectionId}:${issue.issueId}`, issue)
          if (outcome.data.kind === 'fresh') {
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
      if (!failed) {
        lastSyncedAt.value = Date.now()
        nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_INTERVAL_MS)
        scheduleSync()
      }
    } catch (error) {
      if (owner === generation.value && requestId === trackerRequest.value) {
        if (ipcErrorCode(error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialUnavailable = true; credentialStoreUnavailable('youtrack'); return }
        if (isUnavailableRepositoryError(error)) { unavailable = true; unavailableRepository(error) }
        else { failed = true; trackerFailure(path, 'connections', undefined, automatic) }
      }
    } finally {
      if (owner !== generation.value || requestId !== trackerRequest.value || unavailable) background.abandon(taskId)
      else if (credentialUnavailable) background.fail(taskId, CREDENTIAL_STORE_COPY.unavailable, null, false, CREDENTIAL_STORE_UNAVAILABLE_CODE)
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
      const branches = await commands.listBranches(path)
      if (owner !== generation.value || requestId !== mentionRequest.value) return
      if (branches.status === 'error') {
        const unavailable = isRemoteRepository(path)
          ? isUnavailableRemoteSessionError(branches.error)
          : isUnavailableRepositoryError(branches.error)
        if (unavailable) unavailableRepository(branches.error)
        else failure(path, automatic)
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
      void loadMentionedIssues(path, owner, automatic)
    } catch (error) {
      const unavailable = isRemoteRepository(path)
        ? isUnavailableRemoteSessionError(error) : isUnavailableRepositoryError(error)
      if (owner === generation.value && requestId === mentionRequest.value) {
        if (unavailable) unavailableRepository(error)
        else failure(path, automatic)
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
    try {
      const result = await background.track(
        { phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'issues', repoPath: path, subject: target.fullPath, identityKey: path },
        () => commands.listProviderIssues(target, pageCursor, requestedState),
        {
          publishMessage: automatic,
          outcome: response => owner !== generation.value || requestId !== providerRequest.value || path !== props.repoPath
            || response.status === 'error' && classifyProviderRepositoryError(response.error) === 'unavailable' ? TASK_ABANDONED
            : response.status === 'error' ? taskFailed(`${copy.loadFailed} ${providerFailureDetail(response.error)}`) : TASK_SETTLED,
          retry: { available: () => path === props.repoPath && context.getRepository() === target && cursor.value === sourceCursor && issueState.value === requestedState,
            run: () => { void loadPage(pageCursor, generation.value, navigation) } },
        },
      )
      if (owner !== generation.value || requestId !== providerRequest.value || path !== props.repoPath) return
      if (result.status === 'error') {
        if (isUnavailableRepositoryError(result.error)) { unavailableRepository(result.error); return }
        loadError.value = copy.loadFailed
        nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
        scheduleSync()
        if (!automatic) failure(path, false, result.error)
        return
      }
      issues.value = result.data.items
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
        if (isUnavailableRepositoryError(error)) { unavailableRepository(error); return }
        loadError.value = copy.loadFailed
        nextSyncAt.value = Math.max(nextSyncAt.value, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
        scheduleSync()
        if (!automatic) failure(path, false, error)
      }
    } finally {
      if (owner === generation.value && requestId === providerRequest.value) {
        loading.value = false
        providerListReady.value = true
        void loadMentionedIssues(path, owner, automatic)
      }
    }
  }

  return { resolve, unavailableRepository, failure, stopTrackerNotice,
    loadMentionedIssues, loadTrackers, loadMentions, loadPage }
}
return { create, trackerDetail, createWorkBranch, openProviderIssue, openTrackerIssue }
})
