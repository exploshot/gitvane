import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { retryCredentialStore } from '@/api/credentialStore'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { relativeShort } from '@/composables/useRelativeTime'
import { useClock } from '@/composables/useClock'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { issueWorkBranchName, parseBranchIssueReferences, parseIssueReferences, referenceMatchesRepository } from '@/composables/issueReferences'
import {
  isRepositoryAuthorizationError,
  isUnavailableRemoteSessionError,
  isUnavailableRepositoryError,
  trackerFailureDetail,
} from '@/composables/issueErrors'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { REVIEW_RATE_LIMIT_PATTERN, REVIEW_RATE_LIMIT_RETRY_PATTERN, REVIEW_RATE_LIMIT_MS_PER_SECOND } from '@/constants/reviewTabs'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { ISSUE_OPEN_IN_PROVIDER_SHORTCUT, ISSUE_START_WORK_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { ISSUE_AVATAR_INITIALS_LENGTH, ISSUE_FILTER_IDS, ISSUE_MENTION_LOOKUP_LIMIT, ISSUE_RELATION_SOURCE_IDS, ISSUE_ROW_HEIGHT_PX, ISSUE_SOURCE_WIDTH_PX, ISSUE_SORT_IDS, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, ISSUE_SYNC_FAILURE_BACKOFF_MS, ISSUE_SYNC_INTERVAL_MS, ISSUE_SYNC_MINIMUM_DELAY_MS, ISSUE_TIME_UNIT_MS, ISSUE_TRACKER_FIRST_OFFSET, ISSUE_WORK_START_POINT, ISSUE_WORK_SLUG_MAX_LENGTH, ISSUE_WORK_EMPTY_SLUG, REPOSITORY_ISSUES_COPY as copy, trackerIssueToastKey } from '@/constants/repositoryIssues'
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { useProvidersStore } from '@/stores/providers'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/api/ipcCommands'
import { ipcErrorCode } from '@/utils/ipcError'
import type { IssueSource, ProviderIssue, ProviderRepository, RepositoryTrackerBinding, TrackerIssuePreview, TrackerIssueListFailure } from '@/types/generated/bindings'

type VisibleIssue = { kind: 'provider'; key: string; issue: ProviderIssue; source: typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab }
  | { kind: 'tracker'; key: string; issue: TrackerIssuePreview; source: typeof ISSUE_SOURCE_IDS.youtrack }
export function issueIntakeEntryState(entry: VisibleIssue): typeof ISSUE_STATE_IDS[keyof typeof ISSUE_STATE_IDS] {
  if (entry.kind === 'provider') return entry.issue.state === 'closed' ? ISSUE_STATE_IDS.closed : ISSUE_STATE_IDS.open
  return entry.issue.stateCategory
}

export function useIssueIntake(props: Readonly<{ repoPath: string | null }>) {
  type State = { kind: 'loading' } | Exclude<RepositoryProviderLink, { kind: 'connected' }> | { kind: 'ready' }
  type Navigation = 'initial' | 'refresh' | 'sync' | 'state' | 'next' | 'previous'

  type DetailState = { kind: 'idle' } | { kind: 'loading' } | { kind: 'ready'; issue: VisibleIssue } | { kind: 'unavailable' }
  const state = ref<State>({ kind: 'loading' })
  const issues = ref<ProviderIssue[]>([])
  const trackerIssues = ref<TrackerIssuePreview[]>([])
  const mentionedProviderIssues = ref<Map<number, ProviderIssue>>(new Map())
  const mentionedTrackerIssues = ref<Map<string, TrackerIssuePreview>>(new Map())
  const lookupFailures = ref<Map<string, string>>(new Map())
  const trackerBindings = ref<RepositoryTrackerBinding[]>([])
  const trackerLoading = ref(false)
  const trackerError = ref<string | null>(null)
  const trackerOffsets = ref<Map<string, number | null>>(new Map())
  const trackerPages = ref<Map<string, number[]>>(new Map())
  const trackerHosts = ref<Map<string, string>>(new Map())
  const mentioned = ref<Set<string>>(new Set())
  const mentionsReady = ref(false)
  const providerListReady = ref(false)
  const trackerListReady = ref(false)
  const source = ref<typeof ISSUE_SOURCE_IDS[keyof typeof ISSUE_SOURCE_IDS]>(ISSUE_SOURCE_IDS.all)
  const filter = ref<typeof ISSUE_FILTER_IDS[keyof typeof ISSUE_FILTER_IDS]>(ISSUE_FILTER_IDS.open)
  const issueState = ref<typeof ISSUE_STATE_IDS[keyof typeof ISSUE_STATE_IDS]>(ISSUE_STATE_IDS.open)
  const sort = ref<typeof ISSUE_SORT_IDS[keyof typeof ISSUE_SORT_IDS]>(ISSUE_SORT_IDS.updated)
  const search = ref('')
  const selectedKey = ref<string | null>(null)
  let detailRequest = 0
  const detailState = ref<DetailState>({ kind: 'idle' })
  type TrackerDetail = { kind: 'idle' } | { kind: 'loading' } | { kind: 'ready'; issue: TrackerIssuePreview } | { kind: 'unavailable'; reason: string }
  const trackerDetail = ref<TrackerDetail>({ kind: 'idle' })
  const menuKey = ref<string | null>(null)
  const listElement = ref<HTMLElement | null>(null)
  const lastSyncedAt = ref<number | null>(null)
  const now = useClock()
  const branchLinks = ref<Map<string, string[]>>(new Map())
  const providerSource = ref<typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab>(ISSUE_SOURCE_IDS.github)
  const providerLogin = ref<string | null>(null)
  const providerIssues = computed(() => [...new Map([...issues.value, ...mentionedProviderIssues.value.values()]
    .map(issue => [issue.number, issue] as const)).values()])
  const allTrackerIssues = computed(() => [...new Map([...trackerIssues.value, ...mentionedTrackerIssues.value.values()]
    .map(issue => [`${issue.connectionId}:${issue.issueId}`, issue] as const)).values()])
  const visibleProvider = computed(() => source.value !== ISSUE_SOURCE_IDS.youtrack && (source.value === ISSUE_SOURCE_IDS.all || source.value === providerSource.value)
    ? (filter.value === ISSUE_FILTER_IDS.mentioned || issueState.value === ISSUE_STATE_IDS.closed ? providerIssues.value : issues.value).filter(issue => filter.value === ISSUE_FILTER_IDS.open || filter.value === ISSUE_FILTER_IDS.assigned
      ? filter.value === ISSUE_FILTER_IDS.open || (providerLogin.value !== null && issue.assignees.some(assignee => assignee.toLowerCase() === providerLogin.value?.toLowerCase()))
      : mentioned.value.has(`#${issue.number}`) || (repository !== null && [...mentioned.value].some(reference => reference.endsWith(`#${issue.number}`)
        && referenceMatchesRepository(reference.slice(0, -`#${issue.number}`.length), repository?.fullPath ?? '')))) : [])
  const visibleTracker = computed(() => source.value === ISSUE_SOURCE_IDS.all || source.value === ISSUE_SOURCE_IDS.youtrack
    ? (filter.value === ISSUE_FILTER_IDS.mentioned ? allTrackerIssues.value : trackerIssues.value)
      .filter(issue => filter.value !== ISSUE_FILTER_IDS.mentioned || mentioned.value.has(issue.issueId)) : [])
  const visibleIssues = computed<VisibleIssue[]>(() => [
    ...visibleProvider.value.map(issue => ({ kind: 'provider' as const, key: `${providerSource.value}:${issue.number}`, issue, source: providerSource.value })),
    ...visibleTracker.value.map(issue => ({ kind: 'tracker' as const, key: `${issue.connectionId}:${issue.issueId}`, issue, source: ISSUE_SOURCE_IDS.youtrack })),
  ])
  function entryId(entry: VisibleIssue): string { return entry.kind === 'provider' ? `#${entry.issue.number}` : entry.issue.issueId }
  function entryTitle(entry: VisibleIssue): string { return entry.kind === 'provider' ? entry.issue.title : entry.issue.summary }

  function entryTime(entry: VisibleIssue): number | null {
    return entry.issue.updatedAtMillis
  }
  const displayIssues = computed(() => visibleIssues.value.filter(entry => {
    const query = search.value.trim().toLocaleLowerCase()
    return issueIntakeEntryState(entry) === issueState.value
      && (query.length === 0 || `${entryId(entry)} ${entryTitle(entry)}`.toLocaleLowerCase().includes(query))
  }).sort((left, right) => {
    if (sort.value === ISSUE_SORT_IDS.title) return entryTitle(left).localeCompare(entryTitle(right))
    if (sort.value === ISSUE_SORT_IDS.id) return entryId(left).localeCompare(entryId(right))
    return (entryTime(right) ?? 0) - (entryTime(left) ?? 0) || entryId(right).localeCompare(entryId(left))
  }))
  const selectedRow = computed(() => displayIssues.value.find(entry => entry.key === selectedKey.value) ?? null)
  const selected = computed(() => {
    const row = selectedRow.value
    if (row === null) return null
    if (row.kind === 'tracker') return trackerDetail.value.kind === 'ready' ? { ...row, issue: trackerDetail.value.issue } : row
    const detail = detailState.value
    return detail.kind === 'ready' && detail.issue.kind === 'provider' && detail.issue.key === row.key ? detail.issue : row
  })
  const detailLoading = computed(() => selectedRow.value?.kind === 'tracker' ? trackerDetail.value.kind === 'loading' : detailState.value.kind === 'loading')
  const detailUnavailable = computed(() => selectedRow.value?.kind === 'tracker' ? trackerDetail.value.kind === 'unavailable' : detailState.value.kind === 'unavailable')
  watch(selectedKey, key => {
    if (key !== null) return
    detailRequest += 1
    detailState.value = { kind: 'idle' }
    trackerDetail.value = { kind: 'idle' }
  })
  async function loadTrackerDetail(): Promise<void> {
    const entry = selectedRow.value
    if (entry?.kind !== 'tracker') return
    const path = props.repoPath
    const request = ++detailRequest
    trackerDetail.value = { kind: 'loading' }
    if (path === null) { trackerDetail.value = { kind: 'unavailable', reason: copy.unavailable }; return }
    try {
      const result = await commands.getIssueTrackerPreview(path, entry.issue.connectionId, entry.issue.issueId)
      if (request !== detailRequest || path !== props.repoPath || selectedRow.value?.key !== entry.key) return
      if (result.status === 'error') {
        if (classifyProviderRepositoryError(result.error) === 'unavailable') { unavailableRepository(result.error); return }
        trackerDetail.value = { kind: 'unavailable', reason: copy.connectionUnavailable }
        return
      }
      const outcome = result.data
      const identity = outcome.kind === 'found' ? outcome.issue : outcome
      if (identity.connectionId !== entry.issue.connectionId || identity.issueId !== entry.issue.issueId) {
        trackerDetail.value = { kind: 'unavailable', reason: copy.invalidResponse }
      } else if (outcome.kind === 'found') trackerDetail.value = { kind: 'ready', issue: outcome.issue }
      else trackerDetail.value = { kind: 'unavailable', reason: outcome.kind === 'notFound' ? copy.issueNotFound
        : outcome.kind === 'signInRequired' ? copy.signInRequired : trackerFailureDetail(outcome.reason) }
    } catch (error) {
      if (request === detailRequest && path === props.repoPath && selectedRow.value?.key === entry.key) {
        if (classifyProviderRepositoryError(error) === 'unavailable') { unavailableRepository(error); return }
        trackerDetail.value = { kind: 'unavailable', reason: copy.connectionUnavailable }
      }
    }
  }
  watch([selectedKey, () => props.repoPath, () => selectedRow.value?.issue], () => { void loadTrackerDetail() }, { flush: 'sync' })
  const syncTooltip = computed(() => {
    if (lastSyncedAt.value === null || loadError.value !== null || trackerError.value !== null) return copy.refresh
    const age = relativeShort(Math.floor(lastSyncedAt.value / ISSUE_TIME_UNIT_MS), now.value)
    return copy.synced(age)
  })
  const syncIndicator = computed(() => loadError.value !== null || trackerError.value !== null ? 'error'
    : lastSyncedAt.value !== null && now.value - lastSyncedAt.value >= ISSUE_SYNC_INTERVAL_MS ? 'stale' : 'idle')
  const hasTrackerPages = computed(() => [...trackerOffsets.value.values()].some(offset => offset !== null))
  const nextCursor = ref<string | null>(null)
  const cursor = ref<string | null>(null)
  const history = ref<(string | null)[]>([])
  const loading = ref(false)
  const loadError = ref<string | null>(null)
  const opening = ref(false)
  const starting = ref(false)
  const background = useBackgroundTasksStore()
  const shell = useShellStore()
  const messages = useMessagesStore()
  const workspace = useWorkspaceStore()
  let repository: ProviderRepository | null = null
  let generation = 0
  let active = true
  let trackerRequest = 0
  let mentionRequest = 0
  let issueLookupRequest = 0
  let providerRequest = 0
  let syncTimer: ReturnType<typeof setTimeout> | undefined
  let nextSyncAt = 0
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.kind === 'loading' && props.repoPath !== null,
    repoPath: () => props.repoPath, subject: () => copy.linkLoading,
    failure: () => state.value.kind === 'unavailable' || state.value.kind === 'authorization' ? state.value.message : null,
    cancelled: () => state.value.kind === 'credentialStoreUnavailable' })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => detailLoading.value,
    repoPath: () => props.repoPath, subject: () => selectedRow.value?.kind === 'tracker' ? copy.detailLoading : copy.details,
    identityKey: () => JSON.stringify([props.repoPath, selectedKey.value, detailRequest]),
    failure: () => selectedRow.value?.kind === 'tracker' && trackerDetail.value.kind === 'unavailable' ? trackerDetail.value.reason : null })

  function clearSyncTimer(): void { if (syncTimer !== undefined) clearTimeout(syncTimer); syncTimer = undefined }
  function scheduleSync(): void {
    clearSyncTimer()
    if (!active || props.repoPath === null || document.visibilityState === 'hidden' || (state.value.kind !== 'ready' && trackerBindings.value.length === 0)) return
    syncTimer = setTimeout(() => {
      syncTimer = undefined
      if (document.visibilityState === 'hidden') return
      if (loading.value || trackerLoading.value) { scheduleSync(); return }
      refresh(true)
    }, Math.max(nextSyncAt - Date.now(), ISSUE_SYNC_MINIMUM_DELAY_MS))
  }
  function onFocus(): void {
    if (!active || props.repoPath === null || (state.value.kind !== 'ready' && trackerBindings.value.length === 0)) return
    if (Date.now() >= nextSyncAt && !loading.value && !trackerLoading.value) refresh(true)
    else scheduleSync()
  }
  function onVisibility(): void {
    if (document.visibilityState === 'hidden') clearSyncTimer()
    else onFocus()
  }

  type ProviderIssueFailure = { kind: 'rateLimited'; retryAt: number | null } | { kind: 'unavailable' }
  function providerIssueFailure(reason: unknown): ProviderIssueFailure {
    if (typeof reason !== 'object' || reason === null || !('message' in reason) || typeof reason.message !== 'string'
      || !REVIEW_RATE_LIMIT_PATTERN.test(reason.message)) return { kind: 'unavailable' }
    const retry = REVIEW_RATE_LIMIT_RETRY_PATTERN.exec(reason.message)
    return { kind: 'rateLimited', retryAt: retry === null ? null : Date.now() + Number(retry[1]) * REVIEW_RATE_LIMIT_MS_PER_SECOND }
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

  function unavailableRepository(error?: unknown): void {
    if (props.repoPath !== null) {
      background.abandonOwner(props.repoPath, ['issues'])
    }
    generation += 1
    providerRequest += 1
    detailRequest += 1
    trackerRequest += 1
    mentionRequest += 1
    issueLookupRequest += 1
    clearSyncTimer()
    repository = null
    providerLogin.value = null
    issues.value = []
    trackerIssues.value = []
    trackerBindings.value = []
    trackerOffsets.value = new Map()
    trackerPages.value = new Map()
    trackerHosts.value = new Map()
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
    state.value = isRepositoryAuthorizationError(error)
      ? { kind: 'authorization', message: copy.authorization }
      : { kind: 'unavailable', scope: 'repository', message: copy.unavailable }
  }

  function trackerFailure(path: string, connectionId: string, reason?: TrackerIssueListFailure, automatic = false): void {
    trackerError.value = reason === undefined ? copy.connectionUnavailable : trackerFailureDetail(reason)
    if (typeof reason === 'object' && 'rateLimited' in reason) {
      nextSyncAt = Math.max(nextSyncAt, Date.now() + reason.rateLimited.retryAfterSeconds * ISSUE_TIME_UNIT_MS)
    } else nextSyncAt = Math.max(nextSyncAt, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
    scheduleSync()
    if (automatic) background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.youtrack, identityKey: path }, copy.trackerFailed, null)
    if (!automatic) messages.add({ key: trackerIssueToastKey(path, connectionId), severity: 'error', source: copy.title, text: copy.trackerFailed,
      detail: reason === undefined ? copy.connectionUnavailable : trackerFailureDetail(reason) })
  }

  type MentionLookup = { kind: 'provider'; number: number; key: string }
    | { kind: 'tracker'; connectionId: string; issueId: string; key: string }

  async function loadMentionedIssues(path: string, owner: number, automatic = false): Promise<void> {
    const requestId = ++issueLookupRequest
    if ((filter.value !== ISSUE_FILTER_IDS.mentioned && issueState.value !== ISSUE_STATE_IDS.closed) || !mentionsReady.value || !providerListReady.value || !trackerListReady.value) return
    const target = repository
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
      else messages.add({ key: `repository-issues:mentions:${path}`, severity: 'error', source: copy.title, text: copy.loadFailed, detail: copy.mentionLimit })
    }
    const selected = pending.slice(0, ISSUE_MENTION_LOOKUP_LIMIT)
    const results = await Promise.allSettled(selected.map(async lookup => {
      if (lookup.kind === 'provider') {
        if (target === null) throw new Error(copy.providerUnavailable)
        return { kind: 'provider' as const, lookup, result: await useProvidersStore().getIssue(target, lookup.number) }
      }
      return { kind: 'tracker' as const, lookup, result: await commands.getIssueTrackerPreview(path, lookup.connectionId, lookup.issueId) }
    }))
    if (owner !== generation || requestId !== issueLookupRequest || (filter.value !== ISSUE_FILTER_IDS.mentioned && issueState.value !== ISSUE_STATE_IDS.closed)) return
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
          background.recordFailure({ kind: 'issues', repoPath: path, subject: copy.youtrack, identityKey: path }, copy.trackerFailed, null)
        }
        else messages.add({ key: trackerIssueToastKey(path, lookup.connectionId), severity: 'error', source: copy.title, text: copy.trackerFailed, detail })
      }
    }
    mentionedProviderIssues.value = providerFound
    mentionedTrackerIssues.value = trackerFound
    lookupFailures.value = failures
  }

  async function loadTrackers(path: string, owner: number, more = false, refresh = false, automatic = false): Promise<void> {
    const requestId = ++trackerRequest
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
    const taskId = background.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'issues', repoPath: path, subject: copy.youtrack, identityKey: path })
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
      if (owner !== generation || requestId !== trackerRequest) return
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
      if (owner !== generation || requestId !== trackerRequest) return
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
        nextSyncAt = Math.max(nextSyncAt, Date.now() + ISSUE_SYNC_INTERVAL_MS)
        scheduleSync()
      }
    } catch (error) {
      if (owner === generation && requestId === trackerRequest) {
        if (ipcErrorCode(error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialUnavailable = true; credentialStoreUnavailable('youtrack'); return }
        if (isUnavailableRepositoryError(error)) { unavailable = true; unavailableRepository(error) }
        else { failed = true; trackerFailure(path, 'connections', undefined, automatic) }
      }
    } finally {
      if (owner !== generation || requestId !== trackerRequest || unavailable) background.abandon(taskId)
      else if (credentialUnavailable) background.fail(taskId, CREDENTIAL_STORE_COPY.unavailable, null, false, CREDENTIAL_STORE_UNAVAILABLE_CODE)
      else if (failed) background.fail(taskId, copy.trackerFailed, {
        available: () => owner === generation && path === props.repoPath,
        run: () => { void loadTrackers(path, generation, more, true) },
      })
      else background.settle(taskId)
      if (owner === generation && requestId === trackerRequest) {
        trackerLoading.value = false
        trackerListReady.value = true
        void loadMentionedIssues(path, owner, automatic)
      }
    }
  }

  async function loadMentions(path: string, owner: number, automatic = false): Promise<void> {
    const requestId = ++mentionRequest
    try {
      const branches = await commands.listBranches(path)
      if (owner !== generation || requestId !== mentionRequest) return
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
      if (owner === generation && requestId === mentionRequest) {
        if (unavailable) unavailableRepository(error)
        else failure(path, automatic)
      }
    }
  }

  async function loadPage(pageCursor: string | null, owner = generation, navigation: Navigation = 'initial', automatic = false): Promise<void> {
    const target = repository
    const path = props.repoPath
    if (target === null || path === null || loading.value) return
    const requestId = ++providerRequest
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
          outcome: response => owner !== generation || requestId !== providerRequest || path !== props.repoPath
            || response.status === 'error' && classifyProviderRepositoryError(response.error) === 'unavailable' ? TASK_ABANDONED
            : response.status === 'error' ? taskFailed(`${copy.loadFailed} ${providerFailureDetail(response.error)}`) : TASK_SETTLED,
          retry: { available: () => path === props.repoPath && repository === target && cursor.value === sourceCursor && issueState.value === requestedState,
            run: () => { void loadPage(pageCursor, generation, navigation) } },
        },
      )
      if (owner !== generation || requestId !== providerRequest || path !== props.repoPath) return
      if (result.status === 'error') {
        if (isUnavailableRepositoryError(result.error)) { unavailableRepository(result.error); return }
        loadError.value = copy.loadFailed
        nextSyncAt = Math.max(nextSyncAt, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
        scheduleSync()
        if (!automatic) failure(path, false, result.error)
        return
      }
      issues.value = result.data.items
      lastSyncedAt.value = Date.now()
      nextSyncAt = Math.max(nextSyncAt, Date.now() + ISSUE_SYNC_INTERVAL_MS)
      scheduleSync()
      nextCursor.value = result.data.nextCursor
      cursor.value = pageCursor
      if (navigation === 'refresh' || navigation === 'state') history.value = []
      if (navigation === 'next') history.value.push(sourceCursor)
      if (navigation === 'previous') history.value.pop()
    } catch (error) {
      if (owner === generation && requestId === providerRequest && path === props.repoPath) {
        if (isUnavailableRepositoryError(error)) { unavailableRepository(error); return }
        loadError.value = copy.loadFailed
        nextSyncAt = Math.max(nextSyncAt, Date.now() + ISSUE_SYNC_FAILURE_BACKOFF_MS)
        scheduleSync()
        if (!automatic) failure(path, false, error)
      }
    } finally {
      if (owner === generation && requestId === providerRequest) {
        loading.value = false
        providerListReady.value = true
        void loadMentionedIssues(path, owner, automatic)
      }
    }
  }

  async function resolve(path: string | null): Promise<void> {
    const owner = ++generation
    providerRequest += 1
    repository = null
    providerLogin.value = null
    issues.value = []
    mentionedProviderIssues.value = new Map()
    mentionedTrackerIssues.value = new Map()
    lookupFailures.value = new Map()
    trackerBindings.value = []
    mentionsReady.value = false
    providerListReady.value = false
    trackerListReady.value = false
    issueLookupRequest += 1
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
    nextSyncAt = Date.now() + ISSUE_SYNC_INTERVAL_MS
    clearSyncTimer()
    if (path === null) { trackerRequest += 1; mentionRequest += 1; trackerIssues.value = []; trackerLoading.value = false; state.value = { kind: 'unavailable', scope: 'repository', message: copy.noRepository }; return }
    state.value = { kind: 'loading' }
    trackerIssues.value = []
    trackerOffsets.value = new Map()
    trackerPages.value = new Map()
    mentioned.value = new Set()
    void loadTrackers(path, owner)
    if (!isRemoteRepository(path)) void loadMentions(path, owner)
    try {
      const link = await resolveRepositoryIssueProviderLink(path)
      if (owner !== generation) return
      if (link.kind !== 'connected') {
        if (link.kind === 'credentialStoreUnavailable') { credentialStoreUnavailable('provider'); return }
        if (link.kind === 'unavailable') {
          unavailableRepository()
          state.value = { ...link, message: link.scope === 'remoteSession' ? copy.remoteSessionUnavailable : copy.unavailable }
          return
        }
        if (link.kind === 'authorization') { unavailableRepository(); state.value = link; return }
        state.value = link
        if (link.kind === 'notLinked') messages.add({ key: `repository-issues:link:${path}`,
          identity: { kind: 'repository-provider-link', subject: path }, severity: 'warning',
          source: copy.title, text: copy[link.reason] })
        if (link.kind === 'ambiguousRepositories') messages.add({ key: `repository-issues:link:${path}`,
          identity: { kind: 'repository-provider-link', subject: path }, severity: 'warning',
          source: copy.title, text: copy.ambiguous })
        if (link.kind === 'error') failure(path, false, link)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
        return
      }
      const mapped = await commands.mapLinkedProviderRepository(
        link.connectionId, link.repository.providerAccountId, link.repository.fullPath, link.linkedRemoteId ?? null,
      )
      if (owner !== generation) return
      if (mapped.status === 'error') {
        if (ipcErrorCode(mapped.error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialStoreUnavailable(link.connectionId); return }
        if (classifyProviderRepositoryError(mapped.error) === 'unavailable') { unavailableRepository(mapped.error); return }
        state.value = { kind: 'error', message: copy.loadFailed }
        failure(path, false, mapped.error)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
        return
      }
      repository = mapped.data.repository
      const account = useProvidersStore().accounts.find(account => account.connectionId === link.connectionId)
      providerSource.value = account?.kind === 'gitLab' ? ISSUE_SOURCE_IDS.gitlab : ISSUE_SOURCE_IDS.github
      providerLogin.value = account?.login ?? null
      state.value = { kind: 'ready' }
      await loadPage(null, owner)
      if (owner === generation && isRemoteRepository(path)) void loadMentions(path, owner)
    } catch (error) {
      if (owner === generation) {
        if (ipcErrorCode(error) === CREDENTIAL_STORE_UNAVAILABLE_CODE) { credentialStoreUnavailable('provider'); return }
        if (classifyProviderRepositoryError(error) === 'unavailable') { unavailableRepository(error); return }
        state.value = { kind: 'error', message: copy.loadFailed }
        failure(path, false, error)
        providerListReady.value = true
        void loadMentionedIssues(path, owner)
      }
    }
  }

  function refresh(automatic = false): void {
    if (loading.value || trackerLoading.value || props.repoPath === null) return
    if (state.value.kind !== 'ready' && trackerBindings.value.length === 0) { void resolve(props.repoPath); return }
    nextSyncAt = Date.now() + ISSUE_SYNC_INTERVAL_MS
    scheduleSync()
    lookupFailures.value = new Map()
    mentionedProviderIssues.value = new Map()
    mentionedTrackerIssues.value = new Map()
    providerListReady.value = false
    issueLookupRequest += 1
    if (props.repoPath !== null) {
      mentionsReady.value = false
      void loadMentions(props.repoPath, generation, automatic)
      void loadTrackers(props.repoPath, generation, false, true, automatic)
    }
    if (repository === null || source.value === ISSUE_SOURCE_IDS.youtrack) providerListReady.value = true
    else void loadPage(automatic ? cursor.value : null, generation, automatic ? 'sync' : 'refresh', automatic)
  }

  async function startWork(id: string, title: string): Promise<void> {
    const path = props.repoPath
    if (path === null || starting.value) return
    const owner = generation
    starting.value = true
    try {
      const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, ISSUE_WORK_SLUG_MAX_LENGTH).replace(/^-+|-+$/g, '') || ISSUE_WORK_EMPTY_SLUG
      const branchName = issueWorkBranchName(id, slug)
      if (branchName === null) { messages.add({ key: `issue-branch:${path}`, severity: 'error', source: copy.title, text: copy.branchFailed, detail: copy.invalidIssueId }); return }
      const result = await commands.createBranch(path, { branchName, startPoint: ISSUE_WORK_START_POINT })
      if (owner !== generation || path !== props.repoPath || !active) return
      if (result.status === 'error') { messages.add({ key: `issue-branch:${path}`, severity: 'error', source: copy.title, text: copy.branchFailed }); return }
      messages.add({ key: `issue-branch:${path}`, severity: 'info', source: copy.title, text: copy.branchCreated })
      mentionRequest += 1
      mentioned.value = new Set([...mentioned.value, ...parseIssueReferences(branchName).map(reference => reference.issueId)])
      void loadMentionedIssues(path, owner)
      await useRepositoryStore().refreshRepository()
      if (owner !== generation || path !== props.repoPath || !active) return
      refresh()
    } catch {
      if (owner === generation && path === props.repoPath) {
        messages.add({ key: `issue-branch:${path}`, severity: 'error', source: copy.title, text: copy.branchFailed })
      }
    } finally { starting.value = false }
  }

  function next(): void {
    if (nextCursor.value === null || loading.value) return
    void loadPage(nextCursor.value, generation, 'next')
  }

  function previous(): void {
    const previousCursor = history.value.at(-1)
    if (previousCursor === undefined || loading.value) return
    void loadPage(previousCursor, generation, 'previous')
  }

  function moreTrackers(): void {
    if (props.repoPath !== null && !trackerLoading.value) void loadTrackers(props.repoPath, generation, true)
  }

  async function open(issue: ProviderIssue): Promise<void> {
    const target = repository
    if (target === null || opening.value) return
    opening.value = true
    try {
      const result = await commands.openProviderIssueInBrowser(target, issue.number)
      if (result.status === 'error') messages.add({ key: 'repository-issue-open', severity: 'error', source: copy.title, text: copy.openFailed })
    } catch {
      messages.add({ key: 'repository-issue-open', severity: 'error', source: copy.title, text: copy.openFailed })
    } finally { opening.value = false }
  }

  async function openTracker(issue: TrackerIssuePreview): Promise<void> {
    const path = props.repoPath
    if (path === null || opening.value) return
    opening.value = true
    try {
      const result = await commands.openIssueTrackerIssue(path, issue.connectionId, issue.issueId)
      if (result.status === 'error') messages.add({ key: 'repository-issue-open', severity: 'error', source: copy.title, text: copy.openFailed })
    } catch {
      messages.add({ key: 'repository-issue-open', severity: 'error', source: copy.title, text: copy.openFailed })
    } finally { opening.value = false }
  }

  function resetProviderPage(): void {
    providerRequest += 1
    loading.value = false
    issues.value = []
    cursor.value = null
    nextCursor.value = null
    history.value = []
  }

  watch(() => props.repoPath, path => { void resolve(path) }, { immediate: true })
  watch(filter, (current, previous) => {
    issueLookupRequest += 1
    if (props.repoPath === null) return
    if (current === ISSUE_FILTER_IDS.assigned || previous === ISSUE_FILTER_IDS.assigned) void loadTrackers(props.repoPath, generation)
    else if (current === ISSUE_FILTER_IDS.mentioned) void loadMentionedIssues(props.repoPath, generation)
  })
  watch(issueState, current => {
    issueLookupRequest += 1
    if (current === ISSUE_STATE_IDS.open || current === ISSUE_STATE_IDS.closed) {
      if (repository !== null) {
        resetProviderPage()
        if (source.value !== ISSUE_SOURCE_IDS.youtrack) void loadPage(null, generation, 'state')
      }
    }
    if (current === ISSUE_STATE_IDS.closed && props.repoPath !== null) void loadMentionedIssues(props.repoPath, generation)
  })
  watch(source, (current, previous) => {
    if (current === ISSUE_SOURCE_IDS.all || current === ISSUE_SOURCE_IDS.youtrack) {
      if (issueState.value === ISSUE_STATE_IDS.closed) issueState.value = ISSUE_STATE_IDS.open
    }
    if (previous === ISSUE_SOURCE_IDS.youtrack && current !== ISSUE_SOURCE_IDS.youtrack
      && repository !== null && issueState.value !== ISSUE_STATE_IDS.inProgress) {
      resetProviderPage()
      void loadPage(null, generation, 'state')
    }
  })
  watch(() => [state.value.kind, source.value, trackerListReady.value, trackerBindings.value.length, trackerLoading.value, trackerError.value] as const,
    ([kind, selectedSource, ready, count, pending, error]) => {
      if (kind !== 'ready' || selectedSource !== ISSUE_SOURCE_IDS.youtrack || !ready || count > 0 || pending || error !== null) return
      const path = props.repoPath
      if (path === null) return
      messages.add({ key: `repository-issues:tracker:${path}`,
        identity: { kind: 'repository-provider-link', subject: `${path}:tracker` },
        severity: 'warning', source: copy.title, text: copy.trackerUnconfigured })
    })
  watch(displayIssues, entries => {
    if (selectedKey.value !== null && !entries.some(entry => entry.key === selectedKey.value)) selectedKey.value = null
  })
  onMounted(() => {
    document.addEventListener('visibilitychange', onVisibility)
    window.addEventListener('focus', onFocus)
    scheduleSync()
  })
  onBeforeUnmount(() => {
    active = false
    detailRequest += 1
    generation += 1
    trackerRequest += 1
    mentionRequest += 1
    issueLookupRequest += 1
    clearSyncTimer()
    document.removeEventListener('visibilitychange', onVisibility)
    window.removeEventListener('focus', onFocus)
  })

  function selectEntry(entry: VisibleIssue): void {
    selectedKey.value = entry.key
    menuKey.value = null
    if (entry.kind === 'tracker') return
    const request = ++detailRequest
    detailState.value = { kind: 'loading' }
    void (async () => {
      try {
        const target = repository
        if (target === null) { detailState.value = { kind: 'unavailable' }; return }
        const result = await useProvidersStore().getIssue(target, entry.issue.number)
        if (request !== detailRequest || selectedKey.value !== entry.key) return
        if (result.status === 'error') {
          if (isUnavailableRepositoryError(result.error)) { unavailableRepository(result.error); return }
          detailState.value = { kind: 'unavailable' }
          return
        }
        if (result.data.number !== entry.issue.number
          || result.data.source !== entry.issue.source || result.data.webUrl !== entry.issue.webUrl) {
          detailState.value = { kind: 'unavailable' }
          return
        }
        detailState.value = { kind: 'ready', issue: { ...entry, issue: result.data } }
      } catch (error) {
        if (request === detailRequest && selectedKey.value === entry.key) {
          if (isUnavailableRepositoryError(error)) { unavailableRepository(error); return }
          detailState.value = { kind: 'unavailable' }
        }
      }
    })()
  }
  function onRowClick(event: MouseEvent, entry: VisibleIssue): void {
    selectEntry(entry)
    if (event.currentTarget instanceof HTMLElement) event.currentTarget.focus()
  }
  function toggleMenu(entry: VisibleIssue): void {
    const open = menuKey.value !== entry.key
    selectEntry(entry)
    menuKey.value = open ? entry.key : null
  }
  function openEntry(entry: VisibleIssue): void {
    if (entry.kind === 'provider') void open(entry.issue)
    else void openTracker(entry.issue)
    menuKey.value = null
  }
  function startEntry(entry: VisibleIssue): void {
    void startWork(entryId(entry), entryTitle(entry))
    menuKey.value = null
  }
  function entryAssignee(entry: VisibleIssue): string | null {
    return entry.kind === 'provider' ? entry.issue.assignees[0] ?? null
      : entry.issue.assignees[0]?.name ?? entry.issue.assignees[0]?.login ?? null
  }
  function entryInitials(entry: VisibleIssue): string {
    return entryAssignee(entry)?.slice(0, ISSUE_AVATAR_INITIALS_LENGTH).toLocaleUpperCase() ?? ''
  }
  function entryStateLabel(entry: VisibleIssue): string {
    return entry.kind === 'tracker' ? entry.issue.state?.name ?? (entry.issue.resolvedAtMillis === null ? copy.allOpen : copy.closed)
      : entry.issue.state
  }
  function sourceLabel(source: IssueSource): string {
    return source === ISSUE_RELATION_SOURCE_IDS.github ? copy.github : source === ISSUE_RELATION_SOURCE_IDS.gitlab ? copy.gitlab : copy.youtrack
  }
  function linkedBranches(entry: VisibleIssue): string[] {
    const id = entryId(entry)
    const exact = branchLinks.value.get(id) ?? []
    if (entry.kind === 'tracker') return exact
    const target = repository
    const qualified = [...branchLinks.value.entries()].filter(([key]) => target !== null && key.endsWith(id)
      && referenceMatchesRepository(key.slice(0, -id.length), target.fullPath))
      .flatMap(([, names]) => names)
    return [...new Set([...exact, ...qualified])]
  }
  function linkedPullRequests(entry: VisibleIssue): { key: string; label: string }[] {
    const target = repository
    if (target === null) return []
    return workspace.tabs.filter(tab => tab.kind === 'review' && tab.reviewSource === 'provider' && tab.available
      && tab.review.connectionId === target.connectionId && tab.review.fullPath === target.fullPath
      && parseIssueReferences(tab.label).some(reference => reference.kind === entry.kind
        && reference.issueId === entryId(entry) && referenceMatchesRepository(reference.repository, target.fullPath)))
      .map(tab => ({ key: tab.id, label: tab.label }))
  }
  function updatedLabel(entry: VisibleIssue): string {
    const time = entryTime(entry)
    return time === null ? copy.noUpdated : relativeShort(Math.floor(time / ISSUE_TIME_UNIT_MS), now.value)
  }
  function onRowKeydown(event: KeyboardEvent, entry: VisibleIssue, index: number): void {
    if (event.target instanceof HTMLButtonElement && event.key !== 'Escape') return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const offset = event.key === 'ArrowDown' ? 1 : -1
      const next = displayIssues.value[Math.max(0, Math.min(displayIssues.value.length - 1, index + offset))]
      if (next !== undefined) {
        selectEntry(next)
        void nextTick(() => [...(listElement.value?.querySelectorAll<HTMLElement>('[data-issue-key]') ?? [])]
          .find(row => row.dataset.issueKey === next.key)?.focus())
      }
    } else if (event.key === 'Enter') { event.preventDefault(); selectEntry(entry) }
    else if (event.key === 'Escape') { selectedKey.value = null; menuKey.value = null }
    else if (matchesKeyboardShortcut(event, ISSUE_START_WORK_SHORTCUT)) { event.preventDefault(); startEntry(entry) }
    else if (matchesKeyboardShortcut(event, ISSUE_OPEN_IN_PROVIDER_SHORTCUT)) { event.preventDefault(); openEntry(entry) }
  }

  return {
    state,
    issues,
    trackerBindings,
    trackerLoading,
    trackerError,
    trackerHosts,
    trackerListReady,
    source,
    filter,
    issueState,
    sort,
    search,
    selectedKey,
    menuKey,
    listElement,
    now,
    visibleIssues,
    entryId,
    entryTitle,
    entryState: issueIntakeEntryState,
    displayIssues,
    selected,
    detailLoading,
    detailUnavailable,
    loadTrackerDetail,
    syncTooltip,
    syncIndicator,
    hasTrackerPages,
    nextCursor,
    history,
    loading,
    loadError,
    opening,
    starting,
    shell,
    resolve,
    refresh,
    next,
    previous,
    moreTrackers,
    selectEntry,
    onRowClick,
    toggleMenu,
    openEntry,
    startEntry,
    entryAssignee,
    entryInitials,
    entryStateLabel,
    sourceLabel,
    linkedBranches,
    linkedPullRequests,
    updatedLabel,
    onRowKeydown,
    retryCredentialStore,
    CREDENTIAL_STORE_COPY,
    renderSafeMarkdown,
    relativeShort,
    ISSUE_ROW_HEIGHT_PX,
    ISSUE_SOURCE_WIDTH_PX,
    ISSUE_SOURCE_IDS,
    ISSUE_STATE_IDS,
    ISSUE_TIME_UNIT_MS,
    copy,
    useProvidersStore,
  }
}
