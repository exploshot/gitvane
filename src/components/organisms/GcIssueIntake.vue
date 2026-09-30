<script setup lang="ts">
import { ref, watch } from 'vue'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { REPOSITORY_ISSUES_COPY as copy } from '@/constants/repositoryIssues'
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import type { ProviderIssue, ProviderRepository } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null }>()
type State = { kind: 'loading' } | Exclude<RepositoryProviderLink, { kind: 'connected' }> | { kind: 'ready' }
type Navigation = 'initial' | 'refresh' | 'next' | 'previous'
const state = ref<State>({ kind: 'loading' })
const issues = ref<ProviderIssue[]>([])
const nextCursor = ref<string | null>(null)
const cursor = ref<string | null>(null)
const history = ref<(string | null)[]>([])
const loading = ref(false)
const loadError = ref<string | null>(null)
const opening = ref(false)
const background = useBackgroundTasksStore()
const shell = useShellStore()
const toasts = useToastStore()
let repository: ProviderRepository | null = null
let generation = 0

function failure(path: string, message: string): void {
  toasts.show({ key: `repository-issues:${path}`, kind: 'error', message: copy.loadFailed, details: message })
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
  issues.value = []
  history.value = []
  cursor.value = null
  nextCursor.value = null
  loading.value = false
  loadError.value = null
  if (path === null) { state.value = { kind: 'notLinked', reason: 'noRepository' }; return }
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
  void loadPage(null, generation, 'refresh')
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

watch(() => props.repoPath, path => { void resolve(path) }, { immediate: true })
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
    <p v-else-if="state.kind === 'error'" role="alert">{{ copy.loadFailed }} {{ state.message }}</p>
    <template v-else>
      <button type="button" :disabled="loading" @click="refresh">{{ copy.refresh }}</button>
      <p v-if="loading" role="status">{{ copy.loading }}</p>
      <p v-if="loadError" role="alert">{{ copy.loadFailed }} {{ loadError }}</p>
      <p v-if="!loading && loadError === null && issues.length === 0 && nextCursor !== null" role="status">{{ copy.continue }}</p>
      <p v-if="!loading && loadError === null && issues.length === 0 && nextCursor === null">{{ copy.empty }}</p>
      <ul v-if="issues.length">
        <li v-for="issue in issues" :key="issue.number">
          <strong>#{{ issue.number }} {{ issue.title }}</strong>
          <span>{{ issue.author }}</span>
          <button type="button" :disabled="opening" @click="open(issue)">{{ copy.open }}</button>
        </li>
      </ul>
      <div v-if="issues.length || history.length || nextCursor !== null" class="pages">
        <button type="button" :disabled="loading || history.length === 0" @click="previous">{{ copy.previous }}</button>
        <button type="button" :disabled="loading || nextCursor === null" @click="next">{{ copy.next }}</button>
      </div>
    </template>
  </section>
</template>

<style scoped>
.issue-intake { display: grid; gap: 10px; margin-top: 20px; max-width: 620px; }
ul { list-style: none; padding: 0; margin: 0; }
li { display: grid; gap: 7px; padding: 10px 0; border-top: 1px solid var(--gc-bd); overflow-wrap: anywhere; }
.pages { display: flex; gap: 8px; }
button { width: fit-content; padding: 5px 8px; border: 1px solid var(--gc-bd); border-radius: 4px; }
button:disabled { opacity: .5; }
</style>
