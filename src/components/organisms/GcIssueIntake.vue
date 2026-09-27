<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { ISSUE_INTAKE_BRANCH, ISSUE_INTAKE_COPY as copy } from '@/constants/issueTracker'
import { UI_LOCALE } from '@/constants/locale'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { commands } from '@/types/generated/bindings'
import type { IpcError, TrackerIssueListFailure, TrackerIssueListOutcome, TrackerIssuePreview } from '@/types/generated/bindings'

const tracker = useIssueTrackerStore()
const actions = useRepositoryCommands()
const choices = computed(() => tracker.bindings.flatMap(binding =>
  binding.prefixes.map(prefix => ({ value: `${binding.connectionId}:${prefix}`, connectionId: binding.connectionId, prefix }))))
const selected = ref('')
const offset = ref(0)
const pages = ref<number[]>([])
const outcome = ref<TrackerIssueListOutcome | null>(null)
const ipcError = ref<IpcError | null>(null)
const loading = ref(false)
const pending = ref(false)
const actionMessage = ref<string | null>(null)
let request = 0
const choice = computed(() => choices.value.find(item => item.value === selected.value))
const issues = computed<TrackerIssuePreview[]>(() => outcome.value?.kind === 'fresh' || outcome.value?.kind === 'stale' ? outcome.value.issues : [])
const failure = computed<TrackerIssueListFailure | null>(() => outcome.value?.kind === 'unavailable' || outcome.value?.kind === 'stale' ? outcome.value.reason : null)
function failureCopy(reason: TrackerIssueListFailure): string {
  if (typeof reason === 'string') return copy[reason]
  return `${copy.rateLimited} ${reason.rateLimited.retryAfterSeconds} ${copy.retrySeconds}`
}

async function load(): Promise<void> {
  const token = ++request
  const path = tracker.repoPath
  const target = choice.value
  outcome.value = null
  ipcError.value = null
  actionMessage.value = null
  if (path === null || target === undefined) {
    loading.value = false
    return
  }
  loading.value = true
  try {
    const result = await commands.listAssignedIssueTrackerIssues(path, target.connectionId, target.prefix, offset.value)
    if (token !== request || path !== tracker.repoPath || target.value !== selected.value) return
    if (result.status === 'error') ipcError.value = result.error
    else outcome.value = result.data
  } catch {
    if (token === request) outcome.value = { kind: 'unavailable', reason: 'network' }
  } finally {
    if (token === request) loading.value = false
  }
}
watch([() => tracker.repoPath, choices], () => {
  selected.value = choices.value[0]?.value ?? ''
  offset.value = 0
  pages.value = []
}, { immediate: true })
watch([() => tracker.repoPath, selected], () => {
  offset.value = 0
  pages.value = []
  void load()
}, { immediate: true })

function next(): void {
  if (outcome.value?.kind !== 'fresh' && outcome.value?.kind !== 'stale') return
  const nextOffset = outcome.value.nextOffset
  if (nextOffset === null) return
  pages.value.push(offset.value)
  offset.value = nextOffset
  void load()
}
function previous(): void {
  const last = pages.value.pop()
  if (last === undefined) return
  offset.value = last
  void load()
}
async function open(issue: TrackerIssuePreview): Promise<void> {
  const path = tracker.repoPath
  const target = choice.value
  if (path === null || target === undefined || pending.value) return
  pending.value = true
  actionMessage.value = null
  try {
    const result = await commands.openIssueTrackerIssue(path, target.connectionId, issue.issueId)
    if (result.status === 'error' && path === tracker.repoPath && target.value === selected.value) actionMessage.value = copy.openFailed
  } catch { if (path === tracker.repoPath && target.value === selected.value) actionMessage.value = copy.openFailed }
  finally { pending.value = false }
}
async function start(issue: TrackerIssuePreview): Promise<void> {
  if (pending.value || !/^[A-Z][A-Z0-9_]{0,15}-[0-9]{1,10}$/.test(issue.issueId)) return
  const path = tracker.repoPath
  const selection = selected.value
  pending.value = true
  actionMessage.value = null
  const created = await actions.createBranch(`${ISSUE_INTAKE_BRANCH.prefix}${issue.issueId}`, ISSUE_INTAKE_BRANCH.startPoint)
  if (path === tracker.repoPath && selection === selected.value) actionMessage.value = created ? copy.started : copy.startFailed
  pending.value = false
}
</script>

<template>
  <section class="issue-intake" :aria-label="copy.title">
    <h3>{{ copy.title }}</h3>
    <p v-if="choices.length === 0">{{ copy.missingMapping }}</p>
    <template v-else>
      <label>{{ copy.project }} <select v-model="selected"><option v-for="item in choices" :key="item.value" :value="item.value">{{ item.prefix }}</option></select></label>
      <button :disabled="loading" @click="load">{{ copy.refresh }}</button>
      <p v-if="loading" role="status">{{ copy.loading }}</p>
      <p v-if="outcome?.kind === 'missingMapping'" role="alert">{{ copy.missingMapping }}</p>
      <p v-if="ipcError" role="alert">{{ ipcError.code }}: {{ ipcError.message }}</p>
      <p v-if="failure && outcome?.kind === 'unavailable'" role="alert">{{ failureCopy(failure) }}</p>
      <p v-if="outcome?.kind === 'stale'" role="status">{{ copy.stale }} {{ new Date(outcome.fetchedAtMillis).toLocaleString(UI_LOCALE) }}. {{ failureCopy(outcome.reason) }}</p>
      <p v-if="actionMessage" role="status">{{ actionMessage }}</p>
      <p v-if="outcome && (outcome.kind === 'fresh' || outcome.kind === 'stale') && issues.length === 0">{{ copy.empty }}</p>
      <ul v-if="issues.length">
        <li v-for="issue in issues" :key="issue.issueId">
          <strong>{{ issue.issueId }}</strong> {{ issue.summary }}
          <div><button :disabled="pending" @click="open(issue)">{{ copy.open }}</button><button :disabled="pending" @click="start(issue)">{{ copy.start }}</button><button disabled :title="copy.dispatchUnavailable">{{ copy.dispatch }}</button></div>
        </li>
      </ul>
      <p v-if="issues.length">{{ copy.dispatchUnavailable }}</p>
      <div v-if="outcome?.kind === 'fresh' || outcome?.kind === 'stale'" class="pages"><button :disabled="loading || pages.length === 0" @click="previous">{{ copy.previous }}</button><button :disabled="loading || outcome.nextOffset === null" @click="next">{{ copy.next }}</button></div>
    </template>
  </section>
</template>

<style scoped>
.issue-intake { display: grid; gap: 10px; margin-top: 20px; max-width: 620px; }
ul { list-style: none; padding: 0; margin: 0; }
li { padding: 10px 0; border-top: 1px solid var(--gc-bd); overflow-wrap: anywhere; }
li div, .pages { display: flex; gap: 8px; margin-top: 7px; }
button, select { padding: 5px 8px; border: 1px solid var(--gc-bd); border-radius: 4px; }
button:disabled { opacity: .5; }
</style>
