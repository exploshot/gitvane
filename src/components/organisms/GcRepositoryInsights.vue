<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue'

import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { REMOTE_SESSION_ERROR_CODES, REPOSITORY_GONE_ERROR_CODES } from '@/constants/repositoryRefresh'
import {
  INSIGHTS_COPY as copy, INSIGHTS_DAY_MS, INSIGHTS_DEFAULT_DAYS, INSIGHTS_HEAT_CLASSES,
  INSIGHTS_HISTORY_DAYS, INSIGHTS_HOURS, INSIGHTS_POLL_MS, INSIGHTS_SELECTION_LIMIT,
  INSIGHTS_WEEKDAYS, INSIGHTS_EPOCH_WEEKDAY_OFFSET, INSIGHTS_MIN_BAR_PERCENT,
  INSIGHTS_SHORT_SHA_LENGTH, INSIGHTS_GROUPINGS, INSIGHTS_PERCENT, INSIGHTS_DATE_CHARS,
} from '@/constants/repositoryInsights'
import { commands } from '@/types/generated/bindings'
import type {
  ActivityCommit, ActivityGrouping, ActivityQuery, ActivitySelection, IpcError, RepositoryActivity,
} from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()
const emit = defineEmits<{ openCommit: [sha: string] }>()
type InsightFailure = { code: string; message: string }

const today = Math.floor(Date.now() / INSIGHTS_DAY_MS)
const earliest = today - INSIGHTS_HISTORY_DAYS + 1
const fromDay = ref(today - INSIGHTS_DEFAULT_DAYS + 1)
const throughDay = ref(today)
const grouping = ref<ActivityGrouping>('week')
const activity = shallowRef<RepositoryActivity | null>(null)
const selected = ref<ActivitySelection | null>(null)
const matching = shallowRef<ActivityCommit[]>([])
const hasMore = ref(false)
const loading = ref(false)
const failure = ref<InsightFailure | null>(null)
const indexComplete = ref(false)
const snapshot = ref<string | null>(null)
let generation = 0
let requestSerial = 0
let timer: ReturnType<typeof setTimeout> | null = null

useBackgroundStatusTask({ kind: 'component-progress', active: () => activity.value?.state !== 'unavailable'
  && (loading.value || activity.value?.state === 'building' || !indexComplete.value && snapshot.value !== null),
  repoPath: () => props.repoPath, subject: () => copy.loading })

const available = computed(() => activity.value?.state === 'ready' ? activity.value : null)
const calendarCounts = computed(() => new Map(available.value?.calendar.map(day => [day.day, day.commits]) ?? []))
const calendarDays = computed(() => Array.from({ length: throughDay.value - fromDay.value + 1 }, (_, index) => {
  const day = fromDay.value + index
  return { day, commits: calendarCounts.value.get(day) ?? 0 }
}))
const calendarPeak = computed(() => Math.max(1, ...calendarDays.value.map(day => day.commits)))
const volumePeak = computed(() => Math.max(1, ...(available.value?.volume.map(row => row.commits) ?? [])))
const churnPeak = computed(() => Math.max(1, ...(available.value?.volume.map(row => Math.max(row.additions, row.deletions)) ?? [])))
const punchPeak = computed(() => Math.max(1, ...(available.value?.punchCard.map(cell => cell.commits) ?? [])))
const punchRows = computed(() => INSIGHTS_WEEKDAYS.map((weekday, index) => ({
  weekday, cells: available.value?.punchCard.slice(index * INSIGHTS_HOURS, (index + 1) * INSIGHTS_HOURS) ?? [],
})))
const calendarOffset = computed(() => (fromDay.value + INSIGHTS_EPOCH_WEEKDAY_OFFSET) % INSIGHTS_WEEKDAYS.length)

function date(day: number): string { return new Date(day * INSIGHTS_DAY_MS).toISOString().slice(0, INSIGHTS_DATE_CHARS) }
function heat(count: number, peak: number): string {
  const last = INSIGHTS_HEAT_CLASSES.length - 1
  const level = count === 0 ? 0 : Math.max(1, Math.ceil(count / peak * last))
  return INSIGHTS_HEAT_CLASSES[level] ?? INSIGHTS_HEAT_CLASSES[0]
}
function unavailable(reason: 'repository' | 'remoteSession' = 'repository'): void {
  clearTimer()
  failure.value = null
  activity.value = { state: 'unavailable', reason }
  loading.value = false
  snapshot.value = null
  indexComplete.value = true
  selected.value = null
  matching.value = []
  hasMore.value = false
}
function failed(error: InsightFailure): void {
  clearTimer()
  failure.value = error
  activity.value = null
  loading.value = false
  snapshot.value = null
  indexComplete.value = true
  selected.value = null
  matching.value = []
  hasMore.value = false
}
function handleError(error: IpcError): void {
  if (REPOSITORY_GONE_ERROR_CODES.has(error.code)) unavailable()
  else if (REMOTE_SESSION_ERROR_CODES.has(error.code)) unavailable('remoteSession')
  else failed(error)
}
function clearTimer(): void {
  if (timer !== null) clearTimeout(timer)
  timer = null
}
function query(): ActivityQuery {
  return { fromDay: fromDay.value, throughDay: throughDay.value, grouping: grouping.value, selection: selected.value }
}
function identity(owner: number, repo: string, token: string, request: ActivityQuery): string {
  return JSON.stringify([owner, repo, token, request])
}
async function load(owner: number, append = false): Promise<void> {
  const repo = props.repoPath
  const token = snapshot.value
  if (repo === null || token === null) return
  const request = query()
  const serial = ++requestSerial
  const current = identity(owner, repo, token, request)
  const isCurrent = () => serial === requestSerial && props.repoPath !== null && snapshot.value !== null
    && current === identity(generation, props.repoPath, snapshot.value, query())
  loading.value = true
  try {
    const result = await commands.getRepositoryActivity(repo, token, request)
    if (!isCurrent()) return
    if (result.status === 'error') { handleError(result.error); return }
    failure.value = null
    activity.value = result.data
    if (result.data.state === 'unavailable') clearTimer()
    if (result.data.state === 'building') schedule(owner, token)
    if (result.data.state === 'ready' && request.selection !== null && result.data.matches !== null) {
      matching.value = append ? [...matching.value, ...result.data.matches.commits] : result.data.matches.commits
      hasMore.value = result.data.matches.hasMore
    }
  } catch {
    if (isCurrent()) failed({ code: 'ipc', message: copy.failed })
  } finally {
    if (isCurrent()) loading.value = false
  }
}
function schedule(owner: number, token: string): void {
  clearTimer()
  timer = setTimeout(() => { void poll(owner, token) }, INSIGHTS_POLL_MS)
}
function shouldPoll(): boolean {
  return activity.value?.state !== 'unavailable'
    && (!indexComplete.value || activity.value?.state === 'building')
}
async function poll(owner: number, token: string): Promise<void> {
  const repo = props.repoPath
  const serial = requestSerial
  if (owner !== generation || repo === null || snapshot.value !== token) return
  try {
    const result = await commands.getCommitIndexProgress(repo, token)
    if (owner !== generation || props.repoPath !== repo || snapshot.value !== token || serial !== requestSerial) return
    if (result.status === 'error') { handleError(result.error); return }
    if (result.data.snapshot !== token) { failed({ code: 'validation', message: copy.snapshotMismatch }); return }
    indexComplete.value = result.data.isComplete
    const activityLoad = load(owner)
    const loadSerial = requestSerial
    await activityLoad
    if (owner === generation && props.repoPath === repo && snapshot.value === token && loadSerial === requestSerial
      && shouldPoll()) schedule(owner, token)
  } catch {
    if (owner === generation && props.repoPath === repo && snapshot.value === token && serial === requestSerial)
      failed({ code: 'ipc', message: copy.failed })
  }
}
async function start(repo: string | null): Promise<void> {
  const owner = ++generation
  clearTimer()
  failure.value = null
  activity.value = null
  snapshot.value = null
  indexComplete.value = false
  selected.value = null
  matching.value = []
  hasMore.value = false
  if (repo === null) { unavailable(); return }
  loading.value = true
  try {
    const result = await commands.getCommitIndexStatus(repo, null, false)
    if (owner !== generation) return
    if (result.status === 'error') { handleError(result.error); return }
    snapshot.value = result.data.snapshot
    indexComplete.value = result.data.isComplete
    const activityLoad = load(owner)
    const loadSerial = requestSerial
    await activityLoad
    if (owner === generation && snapshot.value !== null && loadSerial === requestSerial
      && shouldPoll()) schedule(owner, snapshot.value)
  } catch {
    if (owner === generation) failed({ code: 'ipc', message: copy.failed })
  }
}
function setFrom(value: string): void {
  fromDay.value = Math.min(Number(value), throughDay.value)
}
function setThrough(value: string): void {
  throughDay.value = Math.max(Number(value), fromDay.value)
}
function choose(from: number, through: number, weekday: number | null = null, hour: number | null = null): void {
  selected.value = {
    fromDay: Math.max(fromDay.value, from), throughDay: Math.min(throughDay.value, through),
    weekday, hour, offset: 0, limit: INSIGHTS_SELECTION_LIMIT,
  }
  matching.value = []
  hasMore.value = false
  void load(generation)
}
function chooseVolume(start: number): void {
  const end = grouping.value === 'day' ? start
    : grouping.value === 'week' ? start + INSIGHTS_WEEKDAYS.length - 1
      : Math.floor(Date.UTC(new Date(start * INSIGHTS_DAY_MS).getUTCFullYear(), new Date(start * INSIGHTS_DAY_MS).getUTCMonth() + 1, 1) / INSIGHTS_DAY_MS) - 1
  choose(start, end)
}
function more(): void {
  if (selected.value === null || !hasMore.value) return
  selected.value = { ...selected.value, offset: matching.value.length }
  void load(generation, true)
}

watch(() => props.repoPath, repo => { void start(repo) }, { immediate: true })
watch([fromDay, throughDay, grouping], () => {
  if (snapshot.value === null) return
  if (activity.value?.state === 'unavailable') { void load(generation); return }
  activity.value = null
  selected.value = null
  matching.value = []
  hasMore.value = false
  void load(generation)
})
onBeforeUnmount(() => { generation += 1; clearTimer() })
</script>

<template>
  <section data-ui="repo.insights" class="flex min-h-0 flex-1 flex-col gap-gc-18 overflow-y-auto p-gc-22" :aria-label="copy.heading">
    <h2 class="text-gc-18 font-semibold">{{ copy.heading }}</h2>
    <div class="flex flex-wrap items-center gap-gc-12">
      <label class="flex items-center gap-gc-6">{{ copy.from }} <span>{{ date(fromDay) }}</span>
        <input data-ui="insights.from" type="range" :min="earliest" :max="today" :value="fromDay" @input="setFrom(($event.target as HTMLInputElement).value)" />
      </label>
      <label class="flex items-center gap-gc-6">{{ copy.through }} <span>{{ date(throughDay) }}</span>
        <input data-ui="insights.through" type="range" :min="earliest" :max="today" :value="throughDay" @input="setThrough(($event.target as HTMLInputElement).value)" />
      </label>
      <div role="group" :aria-label="copy.volume" class="flex gap-gc-4">
        <button v-for="period in INSIGHTS_GROUPINGS" :key="period" type="button" class="gc-settings-button"
          :aria-pressed="grouping === period" @click="grouping = period">{{ copy[period] }}</button>
      </div>
    </div>
    <GcMessageRelay v-if="failure !== null" :message="`${failure.code}: ${failure.message}`" />
    <p v-else-if="activity?.state === 'unavailable'" data-ui="insights.unavailable" role="status">{{ activity.reason === 'remoteSession' ? copy.remoteSessionUnavailable : copy.unavailable }}</p>
    <template v-else-if="available !== null">
      <section :aria-label="copy.calendar" class="rounded-gc-8 border border-bd bg-panel p-gc-14">
        <h3 class="mb-gc-10 font-semibold">{{ copy.calendar }}</h3>
        <div class="flex gap-gc-8 overflow-x-auto">
          <div class="grid shrink-0 grid-rows-7 gap-gc-2 text-gc-10 text-tx3"><span v-for="weekday in INSIGHTS_WEEKDAYS" :key="weekday">{{ weekday }}</span></div>
          <div class="grid grid-flow-col grid-rows-7 gap-gc-2">
            <span v-for="offset in calendarOffset" :key="`blank-${offset}`" aria-hidden="true" class="h-gc-12 w-gc-12" />
            <button v-for="day in calendarDays" :key="day.day" type="button" class="h-gc-12 w-gc-12 rounded-gc-2"
              :class="heat(day.commits, calendarPeak)" :disabled="day.commits === 0"
              :aria-label="copy.dayCell(date(day.day), day.commits)" :title="copy.dayCell(date(day.day), day.commits)"
              @click="choose(day.day, day.day)" />
          </div>
        </div>
      </section>
      <section :aria-label="copy.punchCard" class="rounded-gc-8 border border-bd bg-panel p-gc-14">
        <h3 class="mb-gc-10 font-semibold">{{ copy.punchCard }}</h3>
        <div class="overflow-x-auto">
          <table class="border-separate border-spacing-gc-2 text-gc-10">
            <thead><tr><th scope="col">{{ copy.timezone }}</th><th v-for="hour in INSIGHTS_HOURS" :key="hour" scope="col">{{ hour - 1 }}</th></tr></thead>
            <tbody><tr v-for="row in punchRows" :key="row.weekday">
              <th scope="row" class="pr-gc-6">{{ row.weekday }}</th>
              <td v-for="cell in row.cells" :key="cell.hour">
                <button type="button" class="h-gc-16 w-gc-16 rounded-full"
                  :class="heat(cell.commits, punchPeak)" :disabled="cell.commits === 0"
                  :aria-label="copy.punchCell(row.weekday, cell.hour, cell.commits)"
                  @click="choose(fromDay, throughDay, cell.weekday, cell.hour)" />
              </td>
            </tr></tbody>
          </table>
        </div>
      </section>
      <section :aria-label="copy.volume" class="rounded-gc-8 border border-bd bg-panel p-gc-14">
        <h3 class="mb-gc-10 font-semibold">{{ copy.volume }}</h3>
        <div class="flex h-gc-96 items-end gap-gc-2 overflow-x-auto">
          <button v-for="row in available.volume" :key="row.startDay" type="button" class="min-w-gc-10 shrink-0 rounded-t-gc-2 bg-ac"
            :style="{ height: `${Math.max(INSIGHTS_MIN_BAR_PERCENT, row.commits / volumePeak * INSIGHTS_PERCENT)}%` }"
            :aria-label="copy.volumeCell(date(row.startDay), row.commits, row.additions, row.deletions)"
            :title="copy.volumeCell(date(row.startDay), row.commits, row.additions, row.deletions)"
            @click="chooseVolume(row.startDay)" />
        </div>
      </section>
      <section :aria-label="copy.churn" class="rounded-gc-8 border border-bd bg-panel p-gc-14">
        <h3 class="mb-gc-10 font-semibold">{{ copy.churn }}</h3>
        <div class="flex h-gc-96 items-end gap-gc-2 overflow-x-auto">
          <div v-for="row in available.volume" :key="row.startDay" class="flex h-full min-w-gc-10 shrink-0 items-end gap-px">
            <button type="button" class="w-gc-4 rounded-t-gc-2 bg-green"
              :style="{ height: `${row.additions === 0 ? 0 : Math.max(INSIGHTS_MIN_BAR_PERCENT, row.additions / churnPeak * INSIGHTS_PERCENT)}%` }"
              :disabled="row.additions === 0"
              :aria-label="copy.churnCell(date(row.startDay), row.additions, copy.additions)"
              :title="copy.churnCell(date(row.startDay), row.additions, copy.additions)"
              @click="chooseVolume(row.startDay)" />
            <button type="button" class="w-gc-4 rounded-t-gc-2 bg-red"
              :style="{ height: `${row.deletions === 0 ? 0 : Math.max(INSIGHTS_MIN_BAR_PERCENT, row.deletions / churnPeak * INSIGHTS_PERCENT)}%` }"
              :disabled="row.deletions === 0"
              :aria-label="copy.churnCell(date(row.startDay), row.deletions, copy.deletions)"
              :title="copy.churnCell(date(row.startDay), row.deletions, copy.deletions)"
              @click="chooseVolume(row.startDay)" />
          </div>
        </div>
      </section>
      <section :aria-label="copy.largest" class="rounded-gc-8 border border-bd bg-panel p-gc-14">
        <h3 class="mb-gc-10 font-semibold">{{ copy.largest }}</h3>
        <p v-if="available.largest.length === 0">{{ copy.empty }}</p>
        <ul v-else class="space-y-gc-4">
          <li v-for="commit in available.largest" :key="commit.sha">
            <button type="button" class="w-full text-left hover:text-ac" @click="emit('openCommit', commit.sha)">
              <span class="font-mono">{{ commit.sha.slice(0, INSIGHTS_SHORT_SHA_LENGTH) }}</span> {{ commit.summary }}
              <span class="text-tx3"> · +{{ commit.additions }} −{{ commit.deletions }}</span>
            </button>
          </li>
        </ul>
      </section>
      <section v-if="selected !== null" data-ui="insights.matches" :aria-label="copy.matches" class="rounded-gc-8 border border-bd bg-panel p-gc-14">
        <h3 class="mb-gc-10 font-semibold">{{ copy.matches }}</h3>
        <p v-if="matching.length === 0">{{ copy.empty }}</p>
        <ul v-else class="space-y-gc-4">
          <li v-for="commit in matching" :key="commit.sha">
            <button type="button" class="w-full text-left hover:text-ac" @click="emit('openCommit', commit.sha)">
              <span class="font-mono">{{ commit.sha.slice(0, INSIGHTS_SHORT_SHA_LENGTH) }}</span> {{ commit.summary }}
            </button>
          </li>
        </ul>
        <button v-if="hasMore" type="button" class="gc-settings-button mt-gc-10" @click="more">{{ copy.more }}</button>
      </section>
    </template>
  </section>
</template>
