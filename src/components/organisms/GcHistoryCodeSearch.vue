<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { searchHistory } from '@/api/historySearch'
import { isSuperseded } from '@/utils/superseded'
import { HISTORY_SEARCH_COPY as copy, HISTORY_SEARCH_JOB_KEY, HISTORY_SEARCH_MAX_EXAMINED, HISTORY_SEARCH_MAX_HITS, HISTORY_SEARCH_MAX_PATTERN_BYTES, HISTORY_SEARCH_POLL_MS, HISTORY_SEARCH_SHORT_SHA_CHARS } from '@/constants/historySearch'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import type { HistorySearchHit, HistorySearchOutcome, JobId } from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'

const props = defineProps<{ repoPath: string | null; available: boolean }>()
const emit = defineEmits<{ reveal: [sha: string] }>()
const tasks = useBackgroundTasksStore()
const toasts = useToastStore()
const requestOwner = {}
const queryKey = `${HISTORY_SEARCH_JOB_KEY}:${crypto.randomUUID()}`
const mode = ref<'occurrences' | 'changedLines'>('occurrences')
const pattern = ref('')
const path = ref('')
const hits = ref<HistorySearchHit[]>([])
const state = ref<'idle' | 'running' | 'ready' | 'unavailable' | 'invalid'>('idle')
let generation = 0
let activeJob: JobId | null = null
let timer: ReturnType<typeof setInterval> | null = null
let taskId: number | null = null

function valid(value: unknown): value is HistorySearchOutcome {
  if (typeof value !== 'object' || value === null || !('hits' in value) || !('examined' in value) || !('truncated' in value)) return false
  return Array.isArray(value.hits) && value.hits.length <= HISTORY_SEARCH_MAX_HITS
    && typeof value.examined === 'number' && Number.isSafeInteger(value.examined) && value.examined >= 0 && value.examined <= HISTORY_SEARCH_MAX_EXAMINED
    && typeof value.truncated === 'boolean'
    && value.hits.every((hit: unknown) => typeof hit === 'object' && hit !== null && 'sha' in hit && 'summary' in hit
      && typeof hit.sha === 'string' && /^[a-f0-9]{40}$/.test(hit.sha) && typeof hit.summary === 'string')
}

function clear(): void {
  if (timer !== null) clearInterval(timer)
  timer = null
  if (taskId !== null) tasks.abandon(taskId)
  taskId = null
  const job = activeJob
  activeJob = null
  if (job !== null) void commands.cancelJob({ job, reason: 'requestedByUser' }).catch(() => undefined)
}

watch(() => [props.repoPath, props.available] as const, () => {
  generation += 1
  clear()
  hits.value = []
  state.value = props.repoPath === null || !props.available ? 'unavailable' : 'idle'
}, { immediate: true })
onBeforeUnmount(() => { generation += 1; clear() })

async function poll(job: JobId, task: number, run: number): Promise<void> {
  try {
    const result = await commands.getJobProgress(job)
    if (generation !== run || isSuperseded(result)) return
    if (result.status === 'error') {
      if (result.error.code !== 'job_not_found') { if (timer !== null) clearInterval(timer); timer = null }
      return
    }
    if (result.data.job.queryKey !== job.queryKey || result.data.job.sequence !== job.sequence) return
    if (result.data.phase.kind === 'queued' || result.data.phase.kind === 'running') {
      tasks.setPhase(task, result.data.phase.kind)
    }
    tasks.report(task, result.data.completedUnits, result.data.totalUnits)
  } catch {
    if (generation === run && timer !== null) { clearInterval(timer); timer = null }
  }
}

async function submit(): Promise<void> {
  if (props.repoPath === null || !props.available) { state.value = 'unavailable'; return }
  const input = pattern.value
  if (input.length === 0 || new TextEncoder().encode(input).length > HISTORY_SEARCH_MAX_PATTERN_BYTES) {
    hits.value = []
    state.value = 'invalid'
    toasts.show({ key: `${queryKey}:invalid`, kind: 'error', message: copy.invalid })
    return
  }
  generation += 1
  clear()
  const run = generation
  const repoPath = props.repoPath
  const searchMode = mode.value
  const searchPath = path.value.length === 0 ? null : path.value
  hits.value = []
  state.value = 'running'
  try {
    const job = await issueJobId(queryKey)
    if (generation !== run) { void commands.cancelJob({ job, reason: 'requestedByUser' }).catch(() => undefined); return }
    activeJob = job
    const task = tasks.begin({ kind: 'history-search', repoPath, phase: 'queued', cancel: () => { generation += 1; clear(); state.value = 'idle' } })
    taskId = task
    timer = setInterval(() => { void poll(job, task, run) }, HISTORY_SEARCH_POLL_MS)
    const result = await searchHistory(repoPath, { mode: searchMode, pattern: input, path: searchPath }, job, requestOwner)
    if (generation !== run) return
    if (isSuperseded(result)) { clear(); state.value = 'idle'; return }
    if (result.status === 'error' || !valid(result.data)) {
      state.value = 'unavailable'
      tasks.fail(task, result.status === 'error' ? result.error.message : copy.invalidResult, null)
      taskId = null
      return
    }
    hits.value = result.data.hits
    if (result.data.truncated) tasks.warn({ kind: 'history-search', repoPath,
      subject: copy.search, identityKey: HISTORY_SEARCH_JOB_KEY }, copy.truncated)
    state.value = 'ready'
    tasks.settle(task)
    taskId = null
  } catch {
    if (generation === run) { state.value = 'unavailable'; if (taskId !== null) tasks.fail(taskId, copy.failed, null); taskId = null }
  } finally {
    if (generation === run) {
      if (timer !== null) clearInterval(timer)
      timer = null
      if (state.value === 'unavailable' && activeJob !== null) void commands.cancelJob({ job: activeJob, reason: 'requestedByUser' }).catch(() => undefined)
      activeJob = null
    }
  }
}
</script>

<template>
  <section class="shrink-0 border-b border-bd p-gc-6 text-gc-12" data-ui="history-search">
    <form class="history-search-form" @submit.prevent="submit">
      <label class="history-search-field">{{ copy.heading }}
        <select v-model="mode" data-ui="history-search.mode"><option value="occurrences">{{ copy.stringMode }}</option><option value="changedLines">{{ copy.regexMode }}</option></select>
      </label>
      <label class="history-search-field">{{ copy.pattern }}
        <input v-model="pattern" data-ui="history-search.pattern" :placeholder="copy.patternPlaceholder">
      </label>
      <label class="history-search-field">{{ copy.path }}
        <input v-model="path" data-ui="history-search.path" :placeholder="copy.pathPlaceholder">
      </label>
      <GcButton data-ui="history-search.submit" :disabled="!available || repoPath === null || state === 'running'" @click="submit">{{ copy.search }}</GcButton>
    </form>
    <p v-if="state === 'ready' && hits.length === 0" role="status">{{ copy.empty }}</p>
    <ol v-if="hits.length > 0" class="max-h-40 overflow-y-auto">
      <li v-for="hit in hits" :key="hit.sha"><button type="button" :data-history-hit="hit.sha" @click="emit('reveal', hit.sha)"><code>{{ hit.sha.slice(0, HISTORY_SEARCH_SHORT_SHA_CHARS) }}</code> {{ hit.summary }}</button></li>
    </ol>
  </section>
</template>

<style scoped>
.history-search-form { display: flex; flex-wrap: wrap; align-items: end; gap: var(--gc-size-8); }
.history-search-field { display: grid; flex: 1; min-width: var(--gc-size-150); gap: var(--gc-size-4); color: var(--gc-tx2); font-size: var(--gc-size-11); }
.history-search-field input, .history-search-field select { width: 100%; min-width: 0; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); padding: var(--gc-size-5) var(--gc-size-8); color: var(--gc-tx); }
.history-search-field input:focus-visible, .history-search-field select:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); }
</style>
