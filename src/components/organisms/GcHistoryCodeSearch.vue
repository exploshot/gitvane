<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import { searchHistory } from '@/api/historySearch'
import { isSuperseded } from '@/utils/superseded'
import { HISTORY_SEARCH_COPY as copy, HISTORY_SEARCH_JOB_KEY, HISTORY_SEARCH_MAX_EXAMINED, HISTORY_SEARCH_MAX_HITS, HISTORY_SEARCH_MAX_PATTERN_BYTES, HISTORY_SEARCH_POLL_MS } from '@/constants/historySearch'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import type { HistorySearchHit, HistorySearchOutcome, HistorySearchRequest, JobId } from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'
import { errorMessage, ipcErrorCode, isNonFailureOperation } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null; available: boolean }>()
const emit = defineEmits<{ reveal: [sha: string]; close: [] }>()
const patternInput = ref<InstanceType<typeof GcSearchInput> | null>(null)
onMounted(() => patternInput.value?.focus())
const tasks = useBackgroundTasksStore()
const toasts = useToastStore()
const requestOwner = {}
const queryKey = `${HISTORY_SEARCH_JOB_KEY}:${crypto.randomUUID()}`
const mode = ref<'occurrences' | 'changedLines'>('occurrences')
function selectMode(value: string): void {
  if (value === 'occurrences' || value === 'changedLines') mode.value = value
}
const pattern = ref('')
const path = ref('')
const hits = ref<HistorySearchHit[]>([])
const state = ref<'idle' | 'running' | 'ready' | 'unavailable' | 'invalid'>('idle')
let generation = 0
let activeJob: JobId | null = null
let timer: ReturnType<typeof setInterval> | null = null
let taskId: number | null = null
let active = true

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
onBeforeUnmount(() => { active = false; generation += 1; clear() })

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
  await runSearch(props.repoPath, mode.value, input, path.value.length === 0 ? null : path.value)
}

async function runSearch(repoPath: string, searchMode: HistorySearchRequest['mode'], input: string,
  searchPath: string | null): Promise<void> {
  if (!active || props.repoPath !== repoPath || !props.available) return
  generation += 1
  clear()
  const run = generation
  const identityKey = JSON.stringify([searchMode, input, searchPath])
  const start = { kind: 'history-search' as const, repoPath, identityKey }
  const retry = { available: () => active && props.repoPath === repoPath && props.available,
    run: () => { void runSearch(repoPath, searchMode, input, searchPath) } }
  hits.value = []
  state.value = 'running'
  try {
    const job = await issueJobId(queryKey)
    if (generation !== run) { void commands.cancelJob({ job, reason: 'requestedByUser' }).catch(() => undefined); return }
    activeJob = job
    const task = tasks.begin({ ...start, phase: 'queued', cancel: () => { generation += 1; clear(); state.value = 'idle' } })
    taskId = task
    timer = setInterval(() => { void poll(job, task, run) }, HISTORY_SEARCH_POLL_MS)
    const result = await searchHistory(repoPath, { mode: searchMode, pattern: input, path: searchPath }, job, requestOwner)
    if (generation !== run) return
    if (isSuperseded(result)) { clear(); state.value = 'idle'; return }
    if (result.status === 'error' && isNonFailureOperation(result.error)) { clear(); state.value = 'idle'; return }
    if (result.status === 'error' || !valid(result.data)) {
      state.value = 'unavailable'
      tasks.fail(task, result.status === 'error' ? result.error.message : copy.invalidResult, retry, true,
        result.status === 'error' ? result.error.code : 'validation')
      taskId = null
      return
    }
    hits.value = result.data.hits
    if (result.data.truncated) tasks.warn({ ...start, subject: copy.search }, copy.truncated)
    state.value = 'ready'
    tasks.settle(task)
    taskId = null
  } catch (reason: unknown) {
    if (generation === run && isNonFailureOperation(reason)) { clear(); state.value = 'idle'; return }
    if (generation === run) {
      state.value = 'unavailable'
      if (taskId !== null) tasks.fail(taskId, errorMessage(reason, copy.failed), retry, true, ipcErrorCode(reason))
      else tasks.recordFailure(start, errorMessage(reason, copy.failed), retry, true, ipcErrorCode(reason))
      taskId = null
    }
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
  <section class="shrink-0 border-b border-bd text-gc-12" data-ui="history-search" @keydown.esc.stop.prevent="emit('close')">
    <form @submit.prevent="submit">
    <GcToolbar :label="copy.heading" bordered>
      <template #start>
      <GcSelect :model-value="mode" size="compact" data-ui="history-search.mode" :aria-label="copy.heading" @update:model-value="selectMode"><option value="occurrences">{{ copy.stringMode }}</option><option value="changedLines">{{ copy.regexMode }}</option></GcSelect>
      </template>
      <template #center>
      <GcSearchInput ref="patternInput" v-model="pattern" data-ui="history-search.pattern" :label="copy.pattern" :placeholder="copy.patternPlaceholder" />
      <GcTextInput v-model="path" data-ui="history-search.path" surface="raised" class="min-w-0 px-gc-8 py-gc-4 text-tx" :aria-label="copy.path" :placeholder="copy.pathPlaceholder" />
      </template>
      <template #end>
      <GcButton data-ui="history-search.submit" size="sm" :disabled="!available || repoPath === null || state === 'running'" @click="submit">{{ copy.search }}</GcButton>
      <GcIconButton icon="close" :label="copy.close" data-ui="history-search.close" @click="emit('close')" />
      </template>
    </GcToolbar>
    </form>
    <GcEmptyState v-if="state === 'ready' && hits.length === 0" icon="search" :line="copy.empty" role="status" />
    <ol v-if="hits.length > 0" class="max-h-40 overflow-y-auto">
      <li v-for="hit in hits" :key="hit.sha"><GcButton unstyled type="button" :data-history-hit="hit.sha" @click="emit('reveal', hit.sha)"><GcOidToken :oid="hit.sha" mode="compact" /> {{ hit.summary }}</GcButton></li>
    </ol>
  </section>
</template>

<style scoped>
</style>
