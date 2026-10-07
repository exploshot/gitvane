<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { issueWorkBranchName, parseBranchIssueReferences, parseIssueReferences, referenceMatchesRepository } from '@/composables/issueReferences'
import {
  isUnavailableRemoteSessionError,
  isUnavailableRepositoryError,
  trackerFailureDetail,
} from '@/composables/issueErrors'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { ISSUE_FILTER_IDS, ISSUE_MENTION_LOOKUP_LIMIT, ISSUE_SOURCE_IDS, ISSUE_WORK_START_POINT, ISSUE_WORK_SLUG_MAX_LENGTH, ISSUE_WORK_EMPTY_SLUG, REPOSITORY_ISSUES_COPY as copy, trackerIssueToastKey } from '@/constants/repositoryIssues'
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { useProvidersStore } from '@/stores/providers'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useRepositoryStore } from '@/stores/repository'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import type { ProviderIssue, ProviderRepository, RepositoryTrackerBinding, TrackerIssuePreview, TrackerIssueListFailure } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()
type State = { kind: 'loading' } | Exclude<RepositoryProviderLink, { kind: 'connected' }> | { kind: 'ready' }
type Navigation = 'initial' | 'refresh' | 'next' | 'previous'
const state = ref<State>({ kind: 'loading' })
const issues = ref<ProviderIssue[]>([])
const trackerIssues = ref<TrackerIssuePreview[]>([])
const mentionedProviderIssues = ref<Map<number, ProviderIssue>>(new Map())
const mentionedTrackerIssues = ref<Map<string, TrackerIssuePreview>>(new Map())
const lookupFailures = ref<Map<string, string>>(new Map())
const trackerBindings = ref<RepositoryTrackerBinding[]>([])
const trackerLoading = ref(false)
const trackerOffsets = ref<Map<string, number | null>>(new Map())
const trackerHosts = ref<Map<string, string>>(new Map())
const mentioned = ref<Set<string>>(new Set())
const mentionsReady = ref(false)
const providerListReady = ref(false)
const trackerListReady = ref(false)
const source = ref<typeof ISSUE_SOURCE_IDS[keyof typeof ISSUE_SOURCE_IDS]>(ISSUE_SOURCE_IDS.all)
const filter = ref<typeof ISSUE_FILTER_IDS[keyof typeof ISSUE_FILTER_IDS]>(ISSUE_FILTER_IDS.open)
const providerSource = ref<typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab>(ISSUE_SOURCE_IDS.github)
const providerLogin = ref<string | null>(null)
const providerIssues = computed(() => [...new Map([...issues.value, ...mentionedProviderIssues.value.values()]
  .map(issue => [issue.number, issue] as const)).values()])
const allTrackerIssues = computed(() => [...new Map([...trackerIssues.value, ...mentionedTrackerIssues.value.values()]
  .map(issue => [`${issue.connectionId}:${issue.issueId}`, issue] as const)).values()])
const visibleProvider = computed(() => source.value !== ISSUE_SOURCE_IDS.youtrack && (source.value === ISSUE_SOURCE_IDS.all || source.value === providerSource.value)
  ? (filter.value === ISSUE_FILTER_IDS.mentioned ? providerIssues.value : issues.value).filter(issue => filter.value === ISSUE_FILTER_IDS.open || filter.value === ISSUE_FILTER_IDS.assigned
    ? filter.value === ISSUE_FILTER_IDS.open || (providerLogin.value !== null && issue.assignees.some(assignee => assignee.toLowerCase() === providerLogin.value?.toLowerCase()))
    : mentioned.value.has(`#${issue.number}`) || (repository !== null && [...mentioned.value].some(reference => reference.endsWith(`#${issue.number}`)
      && referenceMatchesRepository(reference.slice(0, -`#${issue.number}`.length), repository?.fullPath ?? '')))) : [])
const visibleTracker = computed(() => source.value === ISSUE_SOURCE_IDS.all || source.value === ISSUE_SOURCE_IDS.youtrack
  ? (filter.value === ISSUE_FILTER_IDS.mentioned ? allTrackerIssues.value : trackerIssues.value)
    .filter(issue => filter.value !== ISSUE_FILTER_IDS.mentioned || mentioned.value.has(issue.issueId)) : [])
type VisibleIssue = { kind: 'provider'; key: string; issue: ProviderIssue; source: typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab }
  | { kind: 'tracker'; key: string; issue: TrackerIssuePreview; source: typeof ISSUE_SOURCE_IDS.youtrack }
const visibleIssues = computed<VisibleIssue[]>(() => [
  ...visibleProvider.value.map(issue => ({ kind: 'provider' as const, key: `${providerSource.value}:${issue.number}`, issue, source: providerSource.value })),
  ...visibleTracker.value.map(issue => ({ kind: 'tracker' as const, key: `${issue.connectionId}:${issue.issueId}`, issue, source: ISSUE_SOURCE_IDS.youtrack })),
])
const nextCursor = ref<string | null>(null)
const cursor = ref<string | null>(null)
const history = ref<(string | null)[]>([])
const loading = ref(false)
const loadError = ref<string | null>(null)
const opening = ref(false)
const starting = ref(false)
const background = useBackgroundTasksStore()
const shell = useShellStore()
const toasts = useToastStore()
let repository: ProviderRepository | null = null
let generation = 0
let trackerRequest = 0
let mentionRequest = 0
let issueLookupRequest = 0
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.kind === 'loading' && props.repoPath !== null,
  repoPath: () => props.repoPath, subject: () => copy.linkLoading })
useBackgroundStatusTask({ kind: 'component-progress', active: () => trackerLoading.value,
  repoPath: () => props.repoPath, subject: () => copy.trackerLoading })

function failure(path: string): void {
  toasts.show({ key: `repository-issues:${path}`, kind: 'error', message: copy.loadFailed, details: copy.providerUnavailable })
}

function unavailableRemoteSession(): void {
  generation += 1
  repository = null
  issues.value = []
  mentionedProviderIssues.value = new Map()
  mentioned.value = new Set()
  nextCursor.value = null
  loading.value = false
  state.value = { kind: 'notLinked', reason: 'unavailable' }
}

function trackerFailure(path: string, connectionId: string, reason?: TrackerIssueListFailure): void {
  toasts.show({ key: trackerIssueToastKey(path, connectionId),
    kind: 'error', message: copy.trackerFailed,
    details: reason === undefined ? copy.connectionUnavailable : trackerFailureDetail(reason) })
}

type MentionLookup = { kind: 'provider'; number: number; key: string }
  | { kind: 'tracker'; connectionId: string; issueId: string; key: string }

async function loadMentionedIssues(path: string, owner: number): Promise<void> {
  const requestId = ++issueLookupRequest
  if (filter.value !== ISSUE_FILTER_IDS.mentioned || !mentionsReady.value || !providerListReady.value || !trackerListReady.value) return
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
    toasts.show({ key: `repository-issues:mentions:${path}`, kind: 'error', message: copy.loadFailed, details: copy.mentionLimit })
  }
  const selected = pending.slice(0, ISSUE_MENTION_LOOKUP_LIMIT)
  const results = await Promise.allSettled(selected.map(async lookup => {
    if (lookup.kind === 'provider') {
      if (target === null) throw new Error(copy.providerUnavailable)
      return { kind: 'provider' as const, lookup, result: await useProvidersStore().getIssue(target, lookup.number) }
    }
    return { kind: 'tracker' as const, lookup, result: await commands.getIssueTrackerPreview(path, lookup.connectionId, lookup.issueId) }
  }))
  if (owner !== generation || requestId !== issueLookupRequest || filter.value !== ISSUE_FILTER_IDS.mentioned) return
  const providerFound = new Map(mentionedProviderIssues.value)
  const trackerFound = new Map(mentionedTrackerIssues.value)
  const failures = new Map(lookupFailures.value)
  for (const [index, settled] of results.entries()) {
    if (settled.status === 'rejected') {
      const attempted = selected[index]
      if (attempted === undefined) continue
      failures.set(attempted.key, attempted.kind === 'provider' ? copy.providerUnavailable : copy.connectionUnavailable)
      if (attempted.kind === 'provider') failure(path)
      else trackerFailure(path, attempted.connectionId)
      continue
    }
    const resolved = settled.value
    if (resolved.kind === 'provider') {
      const { lookup } = resolved
      if (resolved.result.status === 'ok' && resolved.result.data.number === lookup.number) {
        providerFound.set(lookup.number, resolved.result.data)
      } else {
        failures.set(lookup.key, copy.providerUnavailable)
        failure(path)
      }
      continue
    }
    const { lookup } = resolved
    if (resolved.result.status === 'error') {
      failures.set(lookup.key, copy.connectionUnavailable)
      trackerFailure(path, lookup.connectionId)
      continue
    }
    const outcome = resolved.result.data
    const identity = outcome.kind === 'found' ? outcome.issue : outcome
    if (identity.connectionId !== lookup.connectionId || identity.issueId !== lookup.issueId) {
      failures.set(lookup.key, copy.invalidResponse)
      trackerFailure(path, lookup.connectionId, 'invalidResponse')
    } else if (outcome.kind === 'found') {
      trackerFound.set(lookup.key, outcome.issue)
    } else {
      const detail = outcome.kind === 'notFound' ? copy.issueNotFound
        : outcome.kind === 'signInRequired' ? copy.signInRequired : trackerFailureDetail(outcome.reason)
      failures.set(lookup.key, detail)
      toasts.show({ key: trackerIssueToastKey(path, lookup.connectionId), kind: 'error', message: copy.trackerFailed, details: detail })
    }
  }
  mentionedProviderIssues.value = providerFound
  mentionedTrackerIssues.value = trackerFound
  lookupFailures.value = failures
}

async function loadTrackers(path: string, owner: number, more = false, refresh = false): Promise<void> {
  const requestId = ++trackerRequest
  if (isRemoteRepository(path)) {
    trackerBindings.value = []
    trackerIssues.value = []
    trackerLoading.value = false
    trackerListReady.value = true
    void loadMentionedIssues(path, owner)
    return
  }
  const assigned = filter.value === ISSUE_FILTER_IDS.assigned
  trackerLoading.value = true
  if (!more) { trackerListReady.value = false; trackerIssues.value = []; trackerOffsets.value = new Map() }
  try {
    const [connections, bindings] = await Promise.all([
      useIssueTrackerStore().listConnections(), commands.getIssueTrackerBindings(path, refresh),
    ])
    if (owner !== generation || requestId !== trackerRequest) return
    if (connections.status === 'error') { trackerFailure(path, 'connections'); return }
    if (bindings.status === 'error') {
      if (!isUnavailableRepositoryError(bindings.error)) trackerFailure(path, 'bindings')
      return
    }
    trackerHosts.value = new Map(connections.data.map(connection => [connection.connectionId, new URL(connection.baseUrl).host]))
    const connected = new Set(connections.data.map(connection => connection.connectionId))
    trackerBindings.value = bindings.data.bindings.filter(binding => connected.has(binding.connectionId))
    const reportedFailures = new Set<string>()
    const reportFailure = (connectionId: string, reason?: TrackerIssueListFailure): void => {
      if (reportedFailures.has(connectionId)) return
      reportedFailures.add(connectionId)
      trackerFailure(path, connectionId, reason)
    }
    for (const lookup of bindings.data.lookupFailures) {
      if (connected.has(lookup.connectionId)) reportFailure(lookup.connectionId, lookup.reason)
    }
    const requests = bindings.data.bindings.filter(binding => connected.has(binding.connectionId))
      .flatMap(binding => binding.prefixes.map(prefix => ({ connectionId: binding.connectionId, prefix, key: `${binding.connectionId}:${prefix}` })))
      .filter(request => !more || trackerOffsets.value.get(request.key) !== undefined && trackerOffsets.value.get(request.key) !== null)
    const results = await Promise.allSettled(requests.map(async request => ({ request,
      result: await (assigned ? commands.listAssignedIssueTrackerIssues(path, request.connectionId, request.prefix, more ? trackerOffsets.value.get(request.key)! : 0)
        : commands.listOpenIssueTrackerIssues(path, request.connectionId, request.prefix, more ? trackerOffsets.value.get(request.key)! : 0)),
    })))
    if (owner !== generation || requestId !== trackerRequest) return
    const found = new Map<string, TrackerIssuePreview>((more ? trackerIssues.value : []).map(issue => [`${issue.connectionId}:${issue.issueId}`, issue] as const))
    const offsets = new Map(trackerOffsets.value)
    for (const [index, settled] of results.entries()) {
      const request = requests[index]
      if (request === undefined) continue
      if (settled.status === 'rejected') { reportFailure(request.connectionId); continue }
      const outcome = settled.value.result
      if (outcome.status === 'error') { reportFailure(request.connectionId); continue }
      for (const failure of outcome.data.lookupFailures) {
        reportFailure(failure.connectionId, failure.reason)
      }
      if (outcome.data.kind === 'fresh' || outcome.data.kind === 'stale') {
        for (const issue of outcome.data.issues) found.set(`${issue.connectionId}:${issue.issueId}`, issue)
        if (outcome.data.kind === 'fresh') offsets.set(request.key, outcome.data.nextOffset)
      }
      if (outcome.data.kind === 'stale' || outcome.data.kind === 'unavailable') {
        reportFailure(request.connectionId, outcome.data.reason)
      }
    }
    trackerIssues.value = [...found.values()]
    trackerOffsets.value = offsets
  } catch {
    if (owner === generation && requestId === trackerRequest) trackerFailure(path, 'connections')
  } finally {
    if (owner === generation && requestId === trackerRequest) {
      trackerLoading.value = false
      trackerListReady.value = true
      void loadMentionedIssues(path, owner)
    }
  }
}

async function loadMentions(path: string, owner: number): Promise<void> {
  const requestId = ++mentionRequest
  try {
    const branches = await commands.listBranches(path)
    if (owner !== generation || requestId !== mentionRequest) return
    if (branches.status === 'error') {
      const unavailable = isRemoteRepository(path)
        ? isUnavailableRemoteSessionError(branches.error)
        : isUnavailableRepositoryError(branches.error)
      if (unavailable && isRemoteRepository(path)) unavailableRemoteSession()
      else if (!unavailable) failure(path)
      return
    }
    const references = new Set<string>()
    for (const branch of branches.data) {
      if (branch.kind !== 'localBranch' && branch.kind !== 'remoteBranch') continue
      for (const reference of parseBranchIssueReferences(branch)) {
        if (reference.kind === 'mergeRequest') continue
        references.add(reference.repository === null ? reference.issueId : `${reference.repository.toLowerCase()}${reference.issueId}`)
      }
    }
    mentioned.value = references
    mentionsReady.value = true
    void loadMentionedIssues(path, owner)
  } catch (error) {
    const unavailable = isRemoteRepository(path) && isUnavailableRemoteSessionError(error)
    if (owner === generation && requestId === mentionRequest) {
      if (unavailable) unavailableRemoteSession()
      else failure(path)
    }
  }
}

async function loadPage(pageCursor: string | null, owner = generation, navigation: Navigation = 'initial'): Promise<void> {
  const target = repository
  const path = props.repoPath
  if (target === null || path === null || loading.value) return
  const sourceCursor = cursor.value
  loading.value = true
  loadError.value = null
  try {
    const result = await background.track(
      { kind: 'issues', repoPath: path, subject: target.fullPath },
      () => commands.listProviderIssues(target, pageCursor),
      {
        outcome: response => owner !== generation || path !== props.repoPath ? TASK_ABANDONED
          : response.status === 'error' ? taskFailed(copy.loadFailed) : TASK_SETTLED,
        retry: { available: () => path === props.repoPath && repository === target && cursor.value === sourceCursor,
          run: () => { void loadPage(pageCursor, generation, navigation) } },
      },
    )
    if (owner !== generation || path !== props.repoPath) return
    if (result.status === 'error') {
      loadError.value = copy.loadFailed
      failure(path)
      return
    }
    issues.value = result.data.items
    nextCursor.value = result.data.nextCursor
    cursor.value = pageCursor
    if (navigation === 'refresh') history.value = []
    if (navigation === 'next') history.value.push(sourceCursor)
    if (navigation === 'previous') history.value.pop()
    toasts.remove(`repository-issues:${path}`)
  } catch {
    if (owner === generation && path === props.repoPath) {
      loadError.value = copy.loadFailed
      failure(path)
    }
  } finally {
    if (owner === generation) {
      loading.value = false
      providerListReady.value = true
      void loadMentionedIssues(path, owner)
    }
  }
}

async function resolve(path: string | null): Promise<void> {
  const owner = ++generation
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
  if (path === null) { trackerRequest += 1; mentionRequest += 1; trackerIssues.value = []; trackerLoading.value = false; state.value = { kind: 'notLinked', reason: 'noRepository' }; return }
  trackerIssues.value = []
  trackerOffsets.value = new Map()
  mentioned.value = new Set()
  void loadTrackers(path, owner)
  if (!isRemoteRepository(path)) void loadMentions(path, owner)
  state.value = { kind: 'loading' }
  try {
    const link = await resolveRepositoryIssueProviderLink(path)
    if (owner !== generation) return
    if (link.kind !== 'connected') {
      state.value = link
      if (link.kind === 'error') failure(path)
      providerListReady.value = true
      void loadMentionedIssues(path, owner)
      return
    }
    const mapped = await commands.mapProviderRepository(link.connectionId, link.repository.fullPath)
    if (owner !== generation) return
    if (mapped.status === 'error') {
      state.value = { kind: 'error', message: copy.loadFailed }
      failure(path)
      providerListReady.value = true
      void loadMentionedIssues(path, owner)
      return
    }
    repository = mapped.data
    const account = useProvidersStore().accounts.find(account => account.connectionId === link.connectionId)
    providerSource.value = account?.kind === 'gitLab' ? ISSUE_SOURCE_IDS.gitlab : ISSUE_SOURCE_IDS.github
    providerLogin.value = account?.login ?? null
    state.value = { kind: 'ready' }
    await loadPage(null, owner)
    if (owner === generation && isRemoteRepository(path)) void loadMentions(path, owner)
  } catch {
    if (owner === generation) {
      state.value = { kind: 'error', message: copy.loadFailed }
      failure(path)
      providerListReady.value = true
      void loadMentionedIssues(path, owner)
    }
  }
}

function refresh(): void {
  if (loading.value) return
  lookupFailures.value = new Map()
  mentionedProviderIssues.value = new Map()
  mentionedTrackerIssues.value = new Map()
  providerListReady.value = false
  issueLookupRequest += 1
  if (props.repoPath !== null) {
    mentionsReady.value = false
    void loadMentions(props.repoPath, generation)
    void loadTrackers(props.repoPath, generation, false, true)
  }
  if (repository === null) providerListReady.value = true
  else void loadPage(null, generation, 'refresh')
}

async function startWork(id: string, title: string): Promise<void> {
  const path = props.repoPath
  if (path === null || starting.value) return
  const owner = generation
  starting.value = true
  try {
    const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, ISSUE_WORK_SLUG_MAX_LENGTH).replace(/^-+|-+$/g, '') || ISSUE_WORK_EMPTY_SLUG
    const branchName = issueWorkBranchName(id, slug)
    if (branchName === null) { toasts.show({ key: `issue-branch:${path}`, kind: 'error', message: copy.branchFailed, details: copy.invalidIssueId }); return }
    const result = await commands.createBranch(path, { branchName, startPoint: ISSUE_WORK_START_POINT })
    if (owner !== generation || path !== props.repoPath) return
    if (result.status === 'error') { toasts.show({ key: `issue-branch:${path}`, kind: 'error', message: copy.branchFailed }); return }
    toasts.show({ key: `issue-branch:${path}`, kind: 'success', message: copy.branchCreated })
    mentionRequest += 1
    mentioned.value = new Set([...mentioned.value, ...parseIssueReferences(branchName).map(reference => reference.issueId)])
    void loadMentionedIssues(path, owner)
    await useRepositoryStore().refreshRepository()
  } catch {
    if (owner === generation && path === props.repoPath) {
      toasts.show({ key: `issue-branch:${path}`, kind: 'error', message: copy.branchFailed })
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
    if (result.status === 'error') toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed })
  } catch {
    toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed })
  } finally { opening.value = false }
}

async function openTracker(issue: TrackerIssuePreview): Promise<void> {
  const path = props.repoPath
  if (path === null || opening.value) return
  opening.value = true
  try {
    const result = await commands.openIssueTrackerIssue(path, issue.connectionId, issue.issueId)
    if (result.status === 'error') toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed })
  } catch {
    toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed })
  } finally { opening.value = false }
}

watch(() => props.repoPath, path => { void resolve(path) }, { immediate: true })
watch(filter, (current, previous) => {
  issueLookupRequest += 1
  if (props.repoPath === null) return
  if (current === ISSUE_FILTER_IDS.assigned || previous === ISSUE_FILTER_IDS.assigned) void loadTrackers(props.repoPath, generation)
  else if (current === ISSUE_FILTER_IDS.mentioned) void loadMentionedIssues(props.repoPath, generation)
})
</script>

<template>
  <section class="issue-intake" :aria-label="copy.title" :data-issues-state="state.kind">
    <h3>{{ copy.title }}</h3>
    <button v-if="state.kind === 'ready' || trackerBindings.length > 0" data-ui="issues.refresh" type="button" :disabled="loading" @click="refresh">{{ copy.refresh }}</button>
    <template v-if="state.kind === 'notLinked'">
      <p>{{ copy[state.reason] }}</p>
      <button v-if="state.reason === 'unconnectedHost' || state.reason === 'unconnectedAccount'" type="button" @click="shell.openSettings('accounts')">{{ copy.connect }}</button>
    </template>
    <p v-else-if="state.kind === 'ambiguousRepositories'">{{ copy.ambiguous }}</p>
    <p v-else-if="state.kind === 'error'" role="status">{{ copy.loadFailed }}</p>
    <template v-else>
      <p v-if="loadError" role="status">{{ copy.loadFailed }}</p>
      <p v-if="!loading && loadError === null && issues.length === 0 && nextCursor !== null" role="status">{{ copy.continue }}</p>
    </template>
    <div v-if="repoPath !== null" class="filters">
      <label>{{ copy.source }}
        <select v-model="source" :aria-label="copy.source">
          <option :value="ISSUE_SOURCE_IDS.all">{{ copy.allSources }}</option><option :value="ISSUE_SOURCE_IDS.github">{{ copy.github }}</option>
          <option :value="ISSUE_SOURCE_IDS.gitlab">{{ copy.gitlab }}</option><option :value="ISSUE_SOURCE_IDS.youtrack">{{ copy.youtrack }}</option>
        </select>
      </label>
      <label>{{ copy.filter }}
        <select v-model="filter" :aria-label="copy.filter">
          <option :value="ISSUE_FILTER_IDS.open">{{ copy.allOpen }}</option><option :value="ISSUE_FILTER_IDS.assigned">{{ copy.assigned }}</option>
          <option :value="ISSUE_FILTER_IDS.mentioned">{{ copy.mentioned }}</option>
        </select>
      </label>
    </div>
    <ul v-if="visibleIssues.length">
      <li v-for="entry in visibleIssues" :key="entry.key" :data-source="entry.source">
          <span class="source">{{ copy[entry.source] }}{{ entry.kind === 'tracker' ? ` · ${trackerHosts.get(entry.issue.connectionId) ?? entry.issue.connectionId}` : '' }}</span>
        <template v-if="entry.kind === 'provider'">
          <strong>#{{ entry.issue.number }} {{ entry.issue.title }}</strong>
          <span>{{ entry.issue.state }} · {{ entry.issue.author }}</span>
          <span v-if="entry.issue.labels.length">{{ entry.issue.labels.join(', ') }}</span>
          <button type="button" :disabled="opening" @click="open(entry.issue)">{{ copy.open }}</button>
          <button type="button" :disabled="starting" @click="startWork(`#${entry.issue.number}`, entry.issue.title)">{{ copy.startWork }}</button>
        </template>
        <template v-else>
          <strong>{{ entry.issue.issueId }} {{ entry.issue.summary }}</strong>
          <span>{{ entry.issue.state?.name ?? (entry.issue.resolvedAtMillis === null ? copy.allOpen : copy.closed) }} · {{ entry.issue.assignees.map(assignee => assignee.name ?? assignee.login).join(', ') }}</span>
          <span v-if="entry.issue.labels.length">{{ entry.issue.labels.join(', ') }}</span>
          <button type="button" :disabled="opening" @click="openTracker(entry.issue)">{{ copy.open }}</button>
          <button type="button" :disabled="starting" @click="startWork(entry.issue.issueId, entry.issue.summary)">{{ copy.startWork }}</button>
        </template>
      </li>
    </ul>
    <div v-if="state.kind === 'ready' && (issues.length || history.length || nextCursor !== null)" class="pages">
      <button type="button" :disabled="loading || history.length === 0" @click="previous">{{ copy.previous }}</button>
      <button type="button" :disabled="loading || nextCursor === null" @click="next">{{ copy.next }}</button>
    </div>
    <button v-if="[...trackerOffsets.values()].some(offset => offset !== null)" type="button" :disabled="trackerLoading" @click="moreTrackers">{{ copy.loadMore }}</button>
    <p v-if="state.kind === 'ready' && !loading && !trackerLoading && loadError === null && visibleIssues.length === 0 && nextCursor === null">{{ copy.empty }}</p>
  </section>
</template>

<style scoped>
.issue-intake { display: grid; gap: 10px; margin-top: 20px; max-width: 620px; }
ul { list-style: none; padding: 0; margin: 0; }
li { display: grid; gap: 7px; padding: 10px 0; border-top: 1px solid var(--gc-bd); overflow-wrap: anywhere; }
.pages { display: flex; gap: 8px; }
button { width: fit-content; padding: 5px 8px; border: 1px solid var(--gc-bd); border-radius: 4px; }
button:disabled { opacity: .5; }
.filters { display: flex; gap: 10px; }
.filters label { display: grid; gap: 4px; }
.source { color: var(--gc-ac2); font-size: 12px; }
</style>
