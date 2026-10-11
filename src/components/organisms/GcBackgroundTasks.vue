<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { storeToRefs } from 'pinia'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { trapTab } from '@/composables/useFocusTrap'
import { repositoryDisplay, repositoryTabLabel } from '@/composables/useRepositoryPath'
import {
  BACKGROUND_TASK_ANNOUNCE_MS, BACKGROUND_TASK_COPY as copy, BACKGROUND_TASK_ELAPSED_TICK_MS, BACKGROUND_TASK_PERCENT,
} from '@/constants/backgroundTasks'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { CONTEXT_MENU_GEOMETRY } from '@/constants/contextMenu'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTask, BackgroundTaskId } from '@/stores/backgroundTasks'

const store = useBackgroundTasksStore()
const { running, queued } = storeToRefs(store)
const open = ref(false)
const trigger = ref<InstanceType<typeof GcButton> | null>(null)
const panel = ref<HTMLElement | null>(null)
const panelId = `gc-background-tasks-${useId()}`
const headingId = `${panelId}-heading`
const panelBottom = ref(0)
const panelLeft = ref(0)
const now = ref(Date.now())
const announcement = ref('')
let tick: ReturnType<typeof setInterval> | undefined
let announceTimer: ReturnType<typeof setTimeout> | undefined
let lastAnnouncedAt: number | null = null
let stopHistoryProgress: (() => void) | null = null
let historyMounted = true
const historyTasks = new Map<string, { id: BackgroundTaskId; repoPath: string }>()
const HISTORY_PROGRESS_EVENT = 'history-index-progress'

interface HistoryProgress {
  repoPath: string
  snapshot: string
  totalCount: number | null
  activityIndexedCount: number
  lineIndexedCount: number
  activityComplete: boolean
  activityCancelled: boolean
  activityFailure: string | null
}

function historyProgress(value: unknown): value is HistoryProgress {
  if (typeof value !== 'object' || value === null) return false
  const event = value as Partial<HistoryProgress>
  const count = (number: unknown): number is number => typeof number === 'number' && Number.isSafeInteger(number) && number >= 0
  return typeof event.repoPath === 'string' && event.repoPath.length > 0
    && typeof event.snapshot === 'string' && event.snapshot.length > 0
    && (event.totalCount === null || count(event.totalCount))
    && count(event.activityIndexedCount) && count(event.lineIndexedCount)
    && typeof event.activityComplete === 'boolean'
    && typeof event.activityCancelled === 'boolean'
    && (event.activityFailure === null || typeof event.activityFailure === 'string')
    && (event.totalCount === null || count(event.totalCount)
      && count(event.activityIndexedCount) && count(event.lineIndexedCount)
      && event.activityIndexedCount <= event.totalCount && event.lineIndexedCount <= event.totalCount)
}

function handleHistoryProgress(value: unknown): void {
  if (!historyProgress(value)) return
  const key = JSON.stringify([value.repoPath, value.snapshot])
  for (const [other, task] of historyTasks) {
    if (task.repoPath !== value.repoPath || other === key) continue
    store.abandon(task.id)
    historyTasks.delete(other)
  }
  const existing = historyTasks.get(key)
  if (value.activityComplete || value.activityCancelled || value.activityFailure !== null) {
    if (existing !== undefined) {
      if (value.activityComplete) store.settle(existing.id)
      else if (value.activityCancelled) store.abandon(existing.id)
      else if (value.activityFailure !== null) store.fail(existing.id, value.activityFailure, null)
      historyTasks.delete(key)
    } else if (value.activityFailure !== null) {
      store.recordFailure({ kind: 'indexing', repoPath: value.repoPath }, value.activityFailure, null)
    }
    return
  }
  const id = existing?.id ?? store.begin({ kind: 'indexing', phase: 'running',
    repoPath: value.repoPath, identityKey: value.snapshot })
  if (existing === undefined) historyTasks.set(key, { id, repoPath: value.repoPath })
  const total = value.totalCount === null ? null : value.totalCount * 2
  const completed = value.totalCount !== null && value.activityIndexedCount === value.totalCount
    ? value.totalCount + value.lineIndexedCount : value.activityIndexedCount
  store.report(id, completed, total)
}

onMounted(() => {
  if (!isTauri()) return
  void listen<unknown>(HISTORY_PROGRESS_EVENT, event => { handleHistoryProgress(event.payload) })
    .then(stop => {
      if (historyMounted) stopHistoryProgress = stop
      else stop()
    })
    .catch(error => {
      store.recordFailure({ kind: 'indexing' },
        String(error), null)
    })
})

const current = computed(() => running.value[0] ?? queued.value[0] ?? null)
const others = computed(() => Math.max(0, running.value.length + queued.value.length - 1))
const visible = computed(() => open.value || running.value.length > 0 || queued.value.length > 0)
const summary = computed(() => {
  const task = current.value
  if (task === null) return copy.idle
  return task.phase === 'queued' ? copy.announceQueued(label(task), others.value) : copy.announceRunning(label(task), others.value)
})

function label(task: { kind: BackgroundTaskKind; subject: string | null }): string {
  return copy.label(task.kind, task.subject)
}

function percent(task: BackgroundTask): number | null {
  const progress = task.progress
  if (progress === null || progress.total === null || progress.total <= 0) return null
  return Math.min(BACKGROUND_TASK_PERCENT, Math.floor(progress.completed / progress.total * BACKGROUND_TASK_PERCENT))
}

function announce(text: string): void {
  if (announceTimer !== undefined) clearTimeout(announceTimer)
  const wait = lastAnnouncedAt === null ? 0 : Math.max(0, lastAnnouncedAt + BACKGROUND_TASK_ANNOUNCE_MS - Date.now())
  announceTimer = setTimeout(() => {
    announceTimer = undefined
    announcement.value = text
    lastAnnouncedAt = Date.now()
  }, wait)
}

watch(() => [summary.value, current.value !== null] as const, ([text, busy], [, wasBusy]) => {
  if (busy || text !== copy.idle) announce(text)
  else if (wasBusy) announce(copy.finished)
})

function place(): void {
  const anchor = trigger.value?.getElement() ?? null
  const element = panel.value
  if (anchor === null || element === null) return
  const rect = anchor.getBoundingClientRect()
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  panelBottom.value = Math.max(margin, window.innerHeight - rect.top + CONTEXT_MENU_GEOMETRY.triggerGap)
  panelLeft.value = Math.max(margin, Math.min(rect.left, window.innerWidth - element.offsetWidth - margin))
}

function onResize(): void { close() }

function removeListeners(): void {
  window.removeEventListener('resize', onResize)
  if (tick !== undefined) clearInterval(tick)
  tick = undefined
}

function close(restore = false): void {
  const wasOpen = open.value
  open.value = false
  removeListeners()
  if (!restore || !wasOpen) return
  void nextTick(() => { if (trigger.value?.getElement()?.isConnected === true) trigger.value.focus() })
}

async function show(): Promise<void> {
  if (open.value) return
  open.value = true
  now.value = Date.now()
  tick = setInterval(() => { now.value = Date.now() }, BACKGROUND_TASK_ELAPSED_TICK_MS)
  window.addEventListener('resize', onResize)
  await nextTick()
  if (!open.value) return
  place()
  panel.value?.focus()
}

function toggle(): void {
  if (open.value) close(true)
  else void show()
}

function onPanelKeydown(event: KeyboardEvent): void {
  trapTab(panel.value, event)
}

onBeforeUnmount(() => {
  historyMounted = false
  stopHistoryProgress?.()
  for (const task of historyTasks.values()) store.abandon(task.id)
  historyTasks.clear()
  removeListeners()
  if (announceTimer !== undefined) clearTimeout(announceTimer)
})
</script>

<template>
  <span class="inline-flex min-w-0 shrink items-center" data-ui="background-tasks">
    <GcButton size="trigger" variant="trigger"
      v-if="visible" ref="trigger" type="button" data-ui="background-tasks.trigger"
      aria-haspopup="dialog" :aria-expanded="open" :aria-controls="open ? panelId : undefined"
      :aria-label="`${copy.trigger}: ${summary}`"
      class="min-w-0"
      @click="toggle"
    >
      <template v-if="current !== null">
        <GcIcon v-if="current.phase === 'running'" name="spinner" size="tiny" class="motion-safe:animate-spin" aria-hidden="true" />
        <span v-else class="font-mono text-tx3" aria-hidden="true">{{ copy.queued }}</span>
        <span class="truncate" data-ui="background-tasks.label">{{ label(current) }}</span>
        <span v-if="percent(current) !== null" data-ui="background-tasks.status-progress"
          class="h-1 w-gc-48 shrink-0 overflow-hidden rounded-full bg-bd" aria-hidden="true">
          <span class="block h-full rounded-full bg-ac" :style="{ width: `${percent(current)}%` }" />
        </span>
        <span v-if="others > 0" class="font-mono text-tx2" data-ui="background-tasks.more">{{ copy.more(others) }}</span>
      </template>
      <GcIcon v-else name="check" size="tiny" aria-hidden="true" />
    </GcButton>
    <span class="sr-only" role="status" aria-live="polite" aria-atomic="true" data-ui="background-tasks.announcement">{{ announcement }}</span>
    <GcPopover :open="open" :anchor="trigger?.getElement()" :label="copy.heading" @element="panel = $event" @close="close(true)"
        :id="panelId" :aria-labelledby="headingId"
        data-ui="background-tasks.panel"
        class="fixed w-gc-392 overflow-auto p-gc-8 text-gc-12 text-tx focus:outline-none"
        :style="{
          bottom: `${panelBottom}px`,
          left: `${panelLeft}px`,
          maxWidth: `calc(100vw - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          maxHeight: `calc(100vh - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          zIndex: CONTEXT_MENU_GEOMETRY.layer,
        }"
        @keydown="onPanelKeydown"
      >
        <GcSectionHeader :id="headingId" variant="eyebrow" :title="copy.heading" class="px-gc-4 pb-gc-6" />
        <GcEmptyState v-if="running.length === 0 && queued.length === 0" data-ui="background-tasks.idle" icon="clock" :line="copy.idle" />
        <ul v-if="running.length > 0" :aria-label="copy.running" class="flex flex-col gap-gc-2">
          <li v-for="task in running" :key="task.id" data-ui="background-tasks.task" class="flex flex-col gap-gc-4 rounded-gc-4 px-gc-4 py-gc-6">
            <div class="flex min-w-0 items-center gap-gc-6">
              <GcIcon name="spinner" size="tiny" class="motion-safe:animate-spin text-ac" aria-hidden="true" />
              <span class="min-w-0 flex-1 truncate" data-ui="background-tasks.task-label">{{ label(task) }}</span>
              <span class="shrink-0 font-mono text-tx3" data-ui="background-tasks.elapsed">{{ copy.elapsed(now - task.startedAt) }}</span>
              <span v-if="task.queuedWaitMs !== null" class="shrink-0 font-mono text-tx3" data-ui="background-tasks.queued-wait">{{ copy.waited(task.queuedWaitMs) }}</span>
              <GcButton size="compact"
                v-if="task.cancel !== null" type="button" data-ui="background-tasks.cancel" class="shrink-0"
                :disabled="task.cancelling" :aria-label="copy.cancelTask(label(task))" @click="store.cancel(task.id)"
              >{{ task.cancelling ? copy.cancelling : copy.cancel }}</GcButton>
            </div>
            <span v-if="task.detail !== null" class="truncate font-mono text-gc-11 text-tx2" :title="task.detail" data-ui="background-tasks.detail">{{ task.detail }}</span>
            <span v-if="task.repoPath !== null" class="truncate text-gc-11 text-tx3" :title="repositoryDisplay(task.repoPath).displayPath" data-ui="background-tasks.repository">{{ repositoryTabLabel(task.repoPath) }}</span>
            <span v-else-if="task.subject !== null" class="truncate text-gc-11 text-tx3" data-ui="background-tasks.repository">{{ task.subject }}</span>
            <span
              v-if="percent(task) !== null" role="progressbar" :aria-label="copy.progress(label(task))"
              :aria-valuemin="0" :aria-valuemax="BACKGROUND_TASK_PERCENT" :aria-valuenow="percent(task) ?? undefined"
              :aria-valuetext="copy.percent(percent(task) ?? 0)" data-ui="background-tasks.progress"
              class="flex items-center gap-gc-6"
            >
              <span class="h-1 flex-1 overflow-hidden rounded-full bg-bd" aria-hidden="true">
                <span class="block h-full rounded-full bg-ac" :style="{ width: `${percent(task)}%` }" />
              </span>
              <span class="shrink-0 font-mono text-gc-11 text-tx3" aria-hidden="true">{{ copy.percent(percent(task) ?? 0) }}</span>
              <span v-if="task.progress !== null" class="shrink-0 font-mono text-gc-11 text-tx3" data-ui="background-tasks.count">{{ copy.count(task.progress.completed, task.progress.total) }}</span>
            </span>
          </li>
        </ul>
        <template v-if="queued.length > 0">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.queued" class="px-gc-4 pb-gc-4 pt-gc-8" />
          <ul :aria-label="copy.queued" class="flex flex-col gap-gc-2">
            <li v-for="task in queued" :key="task.id" data-ui="background-tasks.queued-task" class="flex min-w-0 items-center gap-gc-6 rounded-gc-4 px-gc-4 py-gc-6">
              <span class="min-w-0 flex-1 truncate">{{ label(task) }}</span>
              <span class="shrink-0 font-mono text-tx3">{{ copy.elapsed(now - task.queuedAt) }}</span>
              <GcButton size="compact"
                v-if="task.cancel !== null" type="button" data-ui="background-tasks.cancel" class="shrink-0"
                :disabled="task.cancelling" :aria-label="copy.cancelTask(label(task))" @click="store.cancel(task.id)"
              >{{ task.cancelling ? copy.cancelling : copy.cancel }}</GcButton>
            </li>
          </ul>
        </template>
    </GcPopover>
  </span>
</template>
