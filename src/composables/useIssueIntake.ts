import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { useIssueIntakeRequests } from '@/composables/useIssueIntakeRequests';
import { useIssueIntakeRows } from '@/composables/useIssueIntakeRows';
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { retryCredentialStore } from '@/api/credentialStore';
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry';
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore';
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown';
import { relativeShort } from '@/composables/useRelativeTime';
import { useClock } from '@/composables/useClock';
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask';
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink';
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents';
import { issueWorkBranchName, parseIssueReferences, referenceMatchesRepository } from '@/composables/issueReferences';
import { trackerFailureDetail } from '@/composables/issueErrors';
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors';
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink';
import { ISSUE_FILTER_IDS, ISSUE_ROW_HEIGHT_PX, ISSUE_SOURCE_WIDTH_PX, ISSUE_SORT_IDS, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, ISSUE_SYNC_INTERVAL_MS, ISSUE_SYNC_MINIMUM_DELAY_MS, ISSUE_WORK_START_POINT, ISSUE_WORK_SLUG_MAX_LENGTH, ISSUE_WORK_EMPTY_SLUG, REPOSITORY_ISSUES_COPY as copy } from '@/constants/repositoryIssues';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import { useShellStore } from '@/stores/shell';
import { useProvidersStore } from '@/stores/providers';
import { useRepositoryStore } from '@/stores/repository';
import { useMessagesStore } from '@/stores/messages';
import { useIssueFlowDraftStore } from '@/stores/issueFlowDraft';
import { useWorkspaceStore } from '@/stores/workspace';
import { commands } from '@/api/ipcCommands';
import { ipcErrorCode } from '@/utils/ipcError';
import type { ProviderIssue, ProviderRepository, RepositoryTrackerBinding, TrackerIssuePreview } from '@/types/generated/bindings';


export type VisibleIssue = { kind: 'provider'; key: string; issue: ProviderIssue; source: typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab }
  | { kind: 'tracker'; key: string; issue: TrackerIssuePreview; source: typeof ISSUE_SOURCE_IDS.youtrack | typeof ISSUE_SOURCE_IDS.jira }
export function issueIntakeEntryState(entry: VisibleIssue): typeof ISSUE_STATE_IDS[keyof typeof ISSUE_STATE_IDS] {
  if (entry.kind === 'provider') return entry.issue.state === 'closed' ? ISSUE_STATE_IDS.closed : ISSUE_STATE_IDS.open
  return entry.issue.stateCategory
}

export type IssueIntakeState = { kind: 'loading' } | Exclude<RepositoryProviderLink, { kind: 'connected' }> | { kind: 'ready' }
export type IssueDetailState = { kind: 'idle' } | { kind: 'loading' } | { kind: 'ready'; issue: VisibleIssue } | { kind: 'unavailable' }

export function useIssueIntake(props: Readonly<{ repoPath: string | null }>) {

  const state = ref<IssueIntakeState>({ kind: 'loading' })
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
  const trackerSources = ref<Map<string, typeof ISSUE_SOURCE_IDS.youtrack | typeof ISSUE_SOURCE_IDS.jira>>(new Map())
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
  const detailRequest = ref(0)
  const detailState = ref<IssueDetailState>({ kind: 'idle' })
  type TrackerDetail = { kind: 'idle' } | { kind: 'loading' } | { kind: 'ready'; issue: TrackerIssuePreview } | { kind: 'unavailable'; reason: string }
  const trackerDetail = ref<TrackerDetail>({ kind: 'idle' })
  const trackerDetailFailureCode = ref<string | null>(null)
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
  const visibleProvider = computed(() => source.value !== ISSUE_SOURCE_IDS.youtrack && source.value !== ISSUE_SOURCE_IDS.jira && (source.value === ISSUE_SOURCE_IDS.all || source.value === providerSource.value)
    ? (filter.value === ISSUE_FILTER_IDS.mentioned || issueState.value === ISSUE_STATE_IDS.closed ? providerIssues.value : issues.value).filter(issue => filter.value === ISSUE_FILTER_IDS.open || filter.value === ISSUE_FILTER_IDS.assigned
      ? filter.value === ISSUE_FILTER_IDS.open || (providerLogin.value !== null && issue.assignees.some(assignee => assignee.toLowerCase() === providerLogin.value?.toLowerCase()))
      : mentioned.value.has(`#${issue.number}`) || (repository !== null && [...mentioned.value].some(reference => reference.endsWith(`#${issue.number}`)
        && referenceMatchesRepository(reference.slice(0, -`#${issue.number}`.length), repository?.fullPath ?? '')))) : [])
  const visibleTracker = computed(() => source.value === ISSUE_SOURCE_IDS.all || source.value === ISSUE_SOURCE_IDS.youtrack || source.value === ISSUE_SOURCE_IDS.jira
    ? (filter.value === ISSUE_FILTER_IDS.mentioned ? allTrackerIssues.value : trackerIssues.value)
      .filter(issue => (source.value === ISSUE_SOURCE_IDS.all || trackerSources.value.get(issue.connectionId) === source.value)
        && (filter.value !== ISSUE_FILTER_IDS.mentioned || mentioned.value.has(issue.issueId))) : [])
  const visibleIssues = computed<VisibleIssue[]>(() => [
    ...visibleProvider.value.map(issue => ({ kind: 'provider' as const, key: `${providerSource.value}:${issue.number}`, issue, source: providerSource.value })),
    ...visibleTracker.value.map(issue => ({ kind: 'tracker' as const, key: `${issue.connectionId}:${issue.issueId}`, issue,
      source: trackerSources.value.get(issue.connectionId) ?? ISSUE_SOURCE_IDS.youtrack })),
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
    detailRequest.value += 1
    detailState.value = { kind: 'idle' }
    trackerDetail.value = { kind: 'idle' }
  })
  async function loadTrackerDetail(): Promise<void> {
    const entry = selectedRow.value
    if (entry?.kind !== 'tracker') return
    const path = props.repoPath
    const request = ++detailRequest.value
    trackerDetail.value = { kind: 'loading' }
    trackerDetailFailureCode.value = null
    if (path === null) { trackerDetail.value = { kind: 'unavailable', reason: copy.unavailable }; return }
    try {
      const result = await commands.getIssueTrackerPreview(path, entry.issue.connectionId, entry.issue.issueId)
      if (request !== detailRequest.value || path !== props.repoPath || selectedRow.value?.key !== entry.key) return
      if (result.status === 'error') {
        if (classifyProviderRepositoryError(result.error) === 'unavailable') { unavailableRepository(result.error); return }
        trackerDetailFailureCode.value = ipcErrorCode(result.error) ?? null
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
      if (request === detailRequest.value && path === props.repoPath && selectedRow.value?.key === entry.key) {
        if (classifyProviderRepositoryError(error) === 'unavailable') { unavailableRepository(error); return }
        trackerDetailFailureCode.value = ipcErrorCode(error) ?? null
        trackerDetail.value = { kind: 'unavailable', reason: copy.connectionUnavailable }
      }
    }
  }
  watch([selectedKey, () => props.repoPath, () => selectedRow.value?.issue], () => { void loadTrackerDetail() }, { flush: 'sync' })
  const syncTooltip = computed(() => {
    if (lastSyncedAt.value === null || loadError.value !== null || trackerError.value !== null) return copy.refresh
    const age = relativeShort(Math.floor(lastSyncedAt.value / MILLISECONDS_PER_SECOND), now.value)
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
  const generation = ref(0)
  let active = true
  const trackerRequest = ref(0)
  const mentionRequest = ref(0)
  const issueLookupRequest = ref(0)
  const providerRequest = ref(0)
  let syncTimer: ReturnType<typeof setTimeout> | undefined
  const nextSyncAt = ref(0)
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.kind === 'loading' && props.repoPath !== null,
    repoPath: () => props.repoPath, subject: () => copy.linkLoading,
    cancelled: () => state.value.kind === 'unavailable' || state.value.kind === 'authorization'
      || state.value.kind === 'credentialStoreUnavailable' })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => detailLoading.value,
    repoPath: () => props.repoPath, subject: () => selectedRow.value?.kind === 'tracker' ? copy.detailLoading : copy.details,
    identityKey: () => JSON.stringify([props.repoPath, selectedKey.value, detailRequest.value]),
    failure: () => selectedRow.value?.kind === 'tracker' && trackerDetail.value.kind === 'unavailable' ? trackerDetail.value.reason : null,
    failureCode: () => trackerDetailFailureCode.value })

  function clearSyncTimer(): void { if (syncTimer !== undefined) clearTimeout(syncTimer); syncTimer = undefined }
  function scheduleSync(): void {
    clearSyncTimer()
    if (!active || props.repoPath === null || document.visibilityState === 'hidden' || (state.value.kind !== 'ready' && trackerBindings.value.length === 0)) return
    syncTimer = setTimeout(() => {
      syncTimer = undefined
      if (document.visibilityState === 'hidden') return
      if (loading.value || trackerLoading.value) { scheduleSync(); return }
      refresh(true)
    }, Math.max(nextSyncAt.value - Date.now(), ISSUE_SYNC_MINIMUM_DELAY_MS))
  }
  function onFocus(): void {
    if (!active || props.repoPath === null || (state.value.kind !== 'ready' && trackerBindings.value.length === 0)) return
    if (Date.now() >= nextSyncAt.value && !loading.value && !trackerLoading.value) refresh(true)
    else scheduleSync()
  }
  function onVisibility(): void {
    if (document.visibilityState === 'hidden') clearSyncTimer()
    else onFocus()
  }

  const { failure, credentialStoreUnavailable, unavailableRepository,
    loadMentionedIssues, loadTrackers, loadMentions, loadPage } = useIssueIntakeRequests({
    props, state, issues, trackerIssues, mentionedProviderIssues, mentionedTrackerIssues,
    lookupFailures, trackerBindings, trackerLoading, trackerError, trackerOffsets, trackerPages,
    trackerHosts, trackerSources, mentioned, mentionsReady, providerListReady, trackerListReady, filter,
    issueState, providerLogin, providerSource, branchLinks, lastSyncedAt, history, cursor,
    nextCursor, loading, loadError, selectedKey, detailState, menuKey, background, messages,
    generation, detailRequest, trackerRequest, mentionRequest, issueLookupRequest,
    providerRequest, nextSyncAt, getRepository: () => repository,
    setRepository: value => { repository = value }, clearSyncTimer, scheduleSync,
  })
  async function resolve(path: string | null): Promise<void> {
    const owner = ++generation.value
    providerRequest.value += 1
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
    if (path === null) { trackerRequest.value += 1; mentionRequest.value += 1; trackerIssues.value = []; trackerLoading.value = false; state.value = { kind: 'unavailable', scope: 'repository', message: copy.noRepository }; return }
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
      repository = mapped.data.repository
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

  function refresh(automatic = false): void {
    if (loading.value || trackerLoading.value || props.repoPath === null) return
    if (state.value.kind !== 'ready' && trackerBindings.value.length === 0) { void resolve(props.repoPath); return }
    nextSyncAt.value = Date.now() + ISSUE_SYNC_INTERVAL_MS
    scheduleSync()
    lookupFailures.value = new Map()
    mentionedProviderIssues.value = new Map()
    mentionedTrackerIssues.value = new Map()
    providerListReady.value = false
    issueLookupRequest.value += 1
    if (props.repoPath !== null) {
      mentionsReady.value = false
      void loadMentions(props.repoPath, generation.value, automatic)
      void loadTrackers(props.repoPath, generation.value, false, true, automatic)
    }
    if (repository === null || source.value === ISSUE_SOURCE_IDS.youtrack || source.value === ISSUE_SOURCE_IDS.jira) providerListReady.value = true
    else void loadPage(automatic ? cursor.value : null, generation.value, automatic ? 'sync' : 'refresh', automatic)
  }

  function refreshTrackerList(): void {
    if (props.repoPath === null) return
    void loadTrackers(props.repoPath, generation.value, false, true)
  }

  async function startWork(id: string, title: string): Promise<void> {
    const path = props.repoPath
    if (path === null || starting.value) return
    const owner = generation.value
    starting.value = true
    try {
      const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, ISSUE_WORK_SLUG_MAX_LENGTH).replace(/^-+|-+$/g, '') || ISSUE_WORK_EMPTY_SLUG
      const branchName = issueWorkBranchName(id, slug)
      if (branchName === null) { messages.add({ key: `issue-branch:${path}`, severity: 'error', source: copy.title, text: copy.branchFailed, detail: copy.invalidIssueId }); return }
      const result = await commands.createBranch(path, { branchName, startPoint: ISSUE_WORK_START_POINT })
      if (owner !== generation.value || path !== props.repoPath || !active) return
      if (result.status === 'error') { messages.add({ key: `issue-branch:${path}`, severity: 'error', source: copy.title, text: copy.branchFailed }); return }
      messages.add({ key: `issue-branch:${path}`, severity: 'info', source: copy.title, text: copy.branchCreated })
      mentionRequest.value += 1
      mentioned.value = new Set([...mentioned.value, ...parseIssueReferences(branchName).map(reference => reference.issueId)])
      void loadMentionedIssues(path, owner)
      await useRepositoryStore().refreshRepository()
      if (owner !== generation.value || path !== props.repoPath || !active) return
      refresh()
    } catch {
      if (owner === generation.value && path === props.repoPath) {
        messages.add({ key: `issue-branch:${path}`, severity: 'error', source: copy.title, text: copy.branchFailed })
      }
    } finally { starting.value = false }
  }

  function prepareJiraFlow(issue: TrackerIssuePreview): void {
    const path = props.repoPath
    if (path === null) return
    useIssueFlowDraftStore().prepare({ repositoryPath: path,
      title: issue.summary, brief: issue.details?.description ?? issue.descriptionExcerpt ?? '' })
    shell.navigate({ view: 'agents', surface: shell.repositorySurface })
  }

  function next(): void {
    if (nextCursor.value === null || loading.value) return
    void loadPage(nextCursor.value, generation.value, 'next')
  }

  function previous(): void {
    const previousCursor = history.value.at(-1)
    if (previousCursor === undefined || loading.value) return
    void loadPage(previousCursor, generation.value, 'previous')
  }

  function moreTrackers(): void {
    if (props.repoPath !== null && !trackerLoading.value) void loadTrackers(props.repoPath, generation.value, true)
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
    providerRequest.value += 1
    loading.value = false
    issues.value = []
    cursor.value = null
    nextCursor.value = null
    history.value = []
  }

  useCredentialStoreFocusRetry(() => state.value.kind === 'credentialStoreUnavailable', () => resolve(props.repoPath))
  watch(() => props.repoPath, path => { void resolve(path) }, { immediate: true })
  watch(filter, (current, previous) => {
    issueLookupRequest.value += 1
    if (props.repoPath === null) return
    if (current === ISSUE_FILTER_IDS.assigned || previous === ISSUE_FILTER_IDS.assigned) void loadTrackers(props.repoPath, generation.value)
    else if (current === ISSUE_FILTER_IDS.mentioned) void loadMentionedIssues(props.repoPath, generation.value)
  })
  watch(issueState, current => {
    issueLookupRequest.value += 1
    if (current === ISSUE_STATE_IDS.open || current === ISSUE_STATE_IDS.closed) {
      if (repository !== null) {
        resetProviderPage()
        if (source.value !== ISSUE_SOURCE_IDS.youtrack && source.value !== ISSUE_SOURCE_IDS.jira) void loadPage(null, generation.value, 'state')
      }
    }
    if (current === ISSUE_STATE_IDS.closed && props.repoPath !== null) void loadMentionedIssues(props.repoPath, generation.value)
  })
  watch(source, (current, previous) => {
    if (current === ISSUE_SOURCE_IDS.all || current === ISSUE_SOURCE_IDS.youtrack || current === ISSUE_SOURCE_IDS.jira) {
      if (issueState.value === ISSUE_STATE_IDS.closed) issueState.value = ISSUE_STATE_IDS.open
    }
    if ((previous === ISSUE_SOURCE_IDS.youtrack || previous === ISSUE_SOURCE_IDS.jira) && current !== ISSUE_SOURCE_IDS.youtrack && current !== ISSUE_SOURCE_IDS.jira
      && repository !== null && issueState.value !== ISSUE_STATE_IDS.inProgress) {
      resetProviderPage()
      void loadPage(null, generation.value, 'state')
    }
  })
  watch(() => [state.value.kind, source.value, trackerListReady.value, trackerBindings.value.length, trackerLoading.value, trackerError.value] as const,
    ([kind, selectedSource, ready, count, pending, error]) => {
      if (kind !== 'ready' || (selectedSource !== ISSUE_SOURCE_IDS.youtrack && selectedSource !== ISSUE_SOURCE_IDS.jira) || !ready || count > 0 || pending || error !== null) return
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
    detailRequest.value += 1
    generation.value += 1
    trackerRequest.value += 1
    mentionRequest.value += 1
    issueLookupRequest.value += 1
    clearSyncTimer()
    document.removeEventListener('visibilitychange', onVisibility)
    window.removeEventListener('focus', onFocus)
  })

  const { selectEntry, onRowClick, toggleMenu, openEntry, startEntry, entryAssignee,
    entryInitials, entryStateLabel, sourceLabel, linkedBranches, linkedPullRequests,
    updatedLabel, onRowKeydown } = useIssueIntakeRows({
    selectedKey, menuKey, listElement, detailState, detailRequest, branchLinks, workspace,
    now, displayIssues, entryId, entryTitle, entryTime, open, openTracker, startWork,
    getRepository: () => repository, unavailableRepository,
  })

  return {
    state,
    issues,
    trackerBindings,
    trackerLoading,
    trackerError,
    trackerHosts,
    trackerSources,
    prepareJiraFlow,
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
    refreshTrackerList,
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
    renderSafeMarkdown,
    relativeShort,
    ISSUE_ROW_HEIGHT_PX,
    ISSUE_SOURCE_WIDTH_PX,
    ISSUE_SOURCE_IDS,
    ISSUE_STATE_IDS,
    copy,
    useProvidersStore,
  }
}
