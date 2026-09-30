<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { ISSUE_BRANCH_REFERENCE_PATTERN, ISSUE_FILTER_IDS, ISSUE_SOURCE_IDS, ISSUE_WORK_BRANCH_PREFIX, ISSUE_WORK_START_POINT, REPOSITORY_ISSUES_COPY as copy } from '@/constants/repositoryIssues'
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import type { ProviderIssue, ProviderRepository, TrackerIssuePreview, TrackerIssueListFailure } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null }>()
type State = { kind: 'loading' } | Exclude<RepositoryProviderLink, { kind: 'connected' }> | { kind: 'ready' }
type Navigation = 'initial' | 'refresh' | 'next' | 'previous'
const state = ref<State>({ kind: 'loading' })
const issues = ref<ProviderIssue[]>([])
const trackerIssues = ref<TrackerIssuePreview[]>([])
const trackerLoading = ref(false)
const mentioned = ref<Set<string>>(new Set())
const source = ref<typeof ISSUE_SOURCE_IDS[keyof typeof ISSUE_SOURCE_IDS]>(ISSUE_SOURCE_IDS.all)
const filter = ref<typeof ISSUE_FILTER_IDS[keyof typeof ISSUE_FILTER_IDS]>(ISSUE_FILTER_IDS.open)
const providerSource = ref<typeof ISSUE_SOURCE_IDS.github | typeof ISSUE_SOURCE_IDS.gitlab>(ISSUE_SOURCE_IDS.github)
const providerLogin = ref<string | null>(null)
const visibleProvider = computed(() => source.value !== ISSUE_SOURCE_IDS.youtrack && (source.value === ISSUE_SOURCE_IDS.all || source.value === providerSource.value)
  ? issues.value.filter(issue => filter.value === ISSUE_FILTER_IDS.open || filter.value === ISSUE_FILTER_IDS.assigned
    ? filter.value === ISSUE_FILTER_IDS.open || (providerLogin.value !== null && issue.assignee === providerLogin.value)
    : mentioned.value.has(`#${issue.number}`)) : [])
const visibleTracker = computed(() => source.value === ISSUE_SOURCE_IDS.all || source.value === ISSUE_SOURCE_IDS.youtrack
  ? trackerIssues.value.filter(issue => filter.value !== ISSUE_FILTER_IDS.mentioned || mentioned.value.has(issue.issueId)) : [])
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

function failure(path: string, message: string): void {
  toasts.show({ key: `repository-issues:${path}`, kind: 'error', message: copy.loadFailed, details: message })
}

function trackerFailure(path: string, connectionId: string, reason: TrackerIssueListFailure | string): void {
  const detail = typeof reason !== 'string' ? copy.rateLimited
    : reason === 'signInRequired' ? copy.signInRequired
      : reason === 'permissionDenied' ? copy.permissionDenied
        : reason === 'network' ? copy.network
          : reason === 'invalidResponse' ? copy.invalidResponse
            : reason === 'connectionUnavailable' ? copy.connectionUnavailable : reason
  toasts.show({ key: `repository-issues:youtrack:${path}:${connectionId}`, kind: 'error', message: copy.trackerFailed, details: detail })
}

async function loadTrackers(path: string, owner: number): Promise<void> {
  const requestId = ++trackerRequest
  const assigned = filter.value === ISSUE_FILTER_IDS.assigned
  trackerLoading.value = true
  trackerIssues.value = []
  try {
    const [connections, bindings] = await Promise.all([
      commands.listIssueTrackerConnections(), commands.getIssueTrackerBindings(path),
    ])
    if (owner !== generation || requestId !== trackerRequest) return
    if (connections.status === 'error') { trackerFailure(path, 'connections', connections.error.message); return }
    if (bindings.status === 'error') { trackerFailure(path, 'bindings', bindings.error.message); return }
    const connected = new Set(connections.data.map(connection => connection.connectionId))
    const requests = bindings.data.filter(binding => connected.has(binding.connectionId))
      .flatMap(binding => binding.prefixes.map(prefix => ({ connectionId: binding.connectionId, prefix })))
    const results = await Promise.allSettled(requests.map(async request => ({ request,
      result: await (assigned ? commands.listAssignedIssueTrackerIssues(path, request.connectionId, request.prefix, 0)
        : commands.listOpenIssueTrackerIssues(path, request.connectionId, request.prefix, 0)),
    })))
    if (owner !== generation || requestId !== trackerRequest) return
    const found: TrackerIssuePreview[] = []
    for (const [index, settled] of results.entries()) {
      const request = requests[index]
      if (request === undefined) continue
      if (settled.status === 'rejected') { trackerFailure(path, request.connectionId, errorMessage(settled.reason, copy.trackerFailed)); continue }
      const outcome = settled.value.result
      if (outcome.status === 'error') { trackerFailure(path, request.connectionId, outcome.error.message); continue }
      if (outcome.data.kind === 'fresh' || outcome.data.kind === 'stale') found.push(...outcome.data.issues)
      if (outcome.data.kind === 'stale' || outcome.data.kind === 'unavailable') trackerFailure(path, request.connectionId, outcome.data.reason)
    }
    trackerIssues.value = found
  } catch (reason: unknown) {
    if (owner === generation && requestId === trackerRequest) trackerFailure(path, 'connections', errorMessage(reason, copy.trackerFailed))
  } finally { if (owner === generation && requestId === trackerRequest) trackerLoading.value = false }
}

async function loadMentions(path: string, owner: number): Promise<void> {
  try {
    const branches = await commands.listBranches(path)
    if (owner !== generation) return
    if (branches.status === 'error') { failure(path, branches.error.message); return }
    const references = new Set<string>()
    for (const branch of branches.data) {
      for (const match of branch.name.matchAll(ISSUE_BRANCH_REFERENCE_PATTERN)) references.add(match[0])
    }
    mentioned.value = references
  } catch (reason: unknown) {
    if (owner === generation) failure(path, errorMessage(reason, copy.loadFailed))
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
          : response.status === 'error' ? taskFailed(response.error.message) : TASK_SETTLED,
        retry: { available: () => path === props.repoPath && repository === target && cursor.value === sourceCursor,
          run: () => { void loadPage(pageCursor, generation, navigation) } },
      },
    )
    if (owner !== generation || path !== props.repoPath) return
    if (result.status === 'error') {
      loadError.value = result.error.message
      failure(path, result.error.message)
      return
    }
    issues.value = result.data.items
    nextCursor.value = result.data.nextCursor
    cursor.value = pageCursor
    if (navigation === 'refresh') history.value = []
    if (navigation === 'next') history.value.push(sourceCursor)
    if (navigation === 'previous') history.value.pop()
    toasts.remove(`repository-issues:${path}`)
  } catch (reason: unknown) {
    if (owner === generation && path === props.repoPath) {
      loadError.value = errorMessage(reason, copy.loadFailed)
      failure(path, loadError.value)
    }
  } finally {
    if (owner === generation) loading.value = false
  }
}

async function resolve(path: string | null): Promise<void> {
  const owner = ++generation
  repository = null
  providerLogin.value = null
  issues.value = []
  history.value = []
  cursor.value = null
  nextCursor.value = null
  loading.value = false
  loadError.value = null
  if (path === null) { trackerRequest += 1; trackerIssues.value = []; trackerLoading.value = false; state.value = { kind: 'notLinked', reason: 'noRepository' }; return }
  trackerIssues.value = []
  mentioned.value = new Set()
  void loadTrackers(path, owner)
  void loadMentions(path, owner)
  state.value = { kind: 'loading' }
  try {
    const link = await resolveRepositoryIssueProviderLink(path)
    if (owner !== generation) return
    if (link.kind !== 'connected') {
      state.value = link
      if (link.kind === 'error') failure(path, link.message)
      return
    }
    const mapped = await commands.mapProviderRepository(link.connectionId, link.repository.fullPath)
    if (owner !== generation) return
    if (mapped.status === 'error') {
      state.value = { kind: 'error', message: mapped.error.message }
      failure(path, mapped.error.message)
      return
    }
    repository = mapped.data
    const account = useProvidersStore().accounts.find(account => account.connectionId === link.connectionId)
    providerSource.value = account?.kind === 'gitLab' ? ISSUE_SOURCE_IDS.gitlab : ISSUE_SOURCE_IDS.github
    providerLogin.value = account?.login ?? null
    state.value = { kind: 'ready' }
    await loadPage(null, owner)
  } catch (reason: unknown) {
    if (owner === generation) {
      const message = errorMessage(reason, copy.loadFailed)
      state.value = { kind: 'error', message }
      failure(path, message)
    }
  }
}

function refresh(): void {
  if (loading.value) return
  if (props.repoPath !== null) void loadTrackers(props.repoPath, generation)
  void loadPage(null, generation, 'refresh')
}

async function startWork(id: string): Promise<void> {
  const path = props.repoPath
  if (path === null || starting.value) return
  starting.value = true
  try {
    const branchName = `${ISSUE_WORK_BRANCH_PREFIX}${id.toLowerCase().replace('#', '-')}`
    const result = await commands.createBranch(path, { branchName, startPoint: ISSUE_WORK_START_POINT })
    if (result.status === 'error') { toasts.show({ key: `issue-branch:${path}`, kind: 'error', message: copy.branchFailed, details: result.error.message }); return }
    toasts.show({ key: `issue-branch:${path}`, kind: 'success', message: copy.branchCreated })
    await useRepositoryStore().refreshRepository()
  } catch (reason: unknown) {
    toasts.show({ key: `issue-branch:${path}`, kind: 'error', message: copy.branchFailed, details: errorMessage(reason, copy.branchFailed) })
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

async function open(issue: ProviderIssue): Promise<void> {
  const target = repository
  if (target === null || opening.value) return
  opening.value = true
  try {
    const result = await commands.openProviderIssueInBrowser(target, issue.number)
    if (result.status === 'error') toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed, details: result.error.message })
  } catch (reason: unknown) {
    toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed, details: errorMessage(reason, copy.openFailed) })
  } finally { opening.value = false }
}

async function openTracker(issue: TrackerIssuePreview): Promise<void> {
  const path = props.repoPath
  if (path === null || opening.value) return
  opening.value = true
  try {
    const result = await commands.openIssueTrackerIssue(path, issue.connectionId, issue.issueId)
    if (result.status === 'error') toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed, details: result.error.message })
  } catch (reason: unknown) {
    toasts.show({ key: 'repository-issue-open', kind: 'error', message: copy.openFailed, details: errorMessage(reason, copy.openFailed) })
  } finally { opening.value = false }
}

watch(() => props.repoPath, path => { void resolve(path) }, { immediate: true })
watch(filter, () => { if (props.repoPath !== null) void loadTrackers(props.repoPath, generation) })
</script>

<template>
  <section class="issue-intake" :aria-label="copy.title" :data-issues-state="state.kind">
    <h3>{{ copy.title }}</h3>
    <p v-if="state.kind === 'loading'" role="status">{{ copy.loading }}</p>
    <template v-else-if="state.kind === 'notLinked'">
      <p>{{ copy[state.reason] }}</p>
      <button v-if="state.reason === 'unconnectedHost' || state.reason === 'unconnectedAccount'" type="button" @click="shell.openSettings('accounts')">{{ copy.connect }}</button>
    </template>
    <p v-else-if="state.kind === 'ambiguousRepositories'">{{ copy.ambiguous }}</p>
    <p v-else-if="state.kind === 'error'" role="status">{{ copy.loadFailed }}</p>
    <template v-else>
      <button type="button" :disabled="loading" @click="refresh">{{ copy.refresh }}</button>
      <p v-if="loading" role="status">{{ copy.loading }}</p>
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
    <p v-if="trackerLoading" role="status">{{ copy.loading }}</p>
    <ul v-if="visibleIssues.length">
      <li v-for="entry in visibleIssues" :key="entry.key" :data-source="entry.source">
        <span class="source">{{ copy[entry.source] }}</span>
        <template v-if="entry.kind === 'provider'">
          <strong>#{{ entry.issue.number }} {{ entry.issue.title }}</strong>
          <span>{{ entry.issue.author }}</span>
          <span v-if="entry.issue.labels.length">{{ entry.issue.labels.join(', ') }}</span>
          <button type="button" :disabled="opening" @click="open(entry.issue)">{{ copy.open }}</button>
          <button type="button" :disabled="starting" @click="startWork(`${entry.source}-${entry.issue.number}`)">{{ copy.startWork }}</button>
        </template>
        <template v-else>
          <strong>{{ entry.issue.issueId }} {{ entry.issue.summary }}</strong>
          <span>{{ entry.issue.state?.name }} · {{ entry.issue.assignees.map(assignee => assignee.name ?? assignee.login).join(', ') }}</span>
          <span v-if="entry.issue.labels.length">{{ entry.issue.labels.join(', ') }}</span>
          <button type="button" :disabled="opening" @click="openTracker(entry.issue)">{{ copy.open }}</button>
          <button type="button" :disabled="starting" @click="startWork(entry.issue.issueId)">{{ copy.startWork }}</button>
        </template>
      </li>
    </ul>
    <div v-if="state.kind === 'ready' && (issues.length || history.length || nextCursor !== null)" class="pages">
      <button type="button" :disabled="loading || history.length === 0" @click="previous">{{ copy.previous }}</button>
      <button type="button" :disabled="loading || nextCursor === null" @click="next">{{ copy.next }}</button>
    </div>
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
