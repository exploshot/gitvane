<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcBackgroundTaskRow from '@/components/molecules/GcBackgroundTaskRow.vue'
import { storeToRefs } from 'pinia'
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { useStatusPanelPopover } from '@/composables/useStatusPanelPopover'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import {
  BACKGROUND_TASK_ANNOUNCE_MS, BACKGROUND_TASK_COPY as copy, BACKGROUND_TASK_ELAPSED_TICK_MS, BACKGROUND_TASK_PERCENT,
} from '@/constants/backgroundTasks'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { canOpenCompletedClone, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTask } from '@/stores/backgroundTasks'

const store = useBackgroundTasksStore()
const navigation = useRepositoryNavigation()
const { running, queued, completed } = storeToRefs(store)
const trigger = ref<InstanceType<typeof GcButton> | null>(null)
const panelId = `gc-background-tasks-${useId()}`
const headingId = `${panelId}-heading`
const now = ref(Date.now())
const announcement = ref('')
let tick: ReturnType<typeof setInterval> | undefined
let announceTimer: ReturnType<typeof setTimeout> | undefined
let lastAnnouncedAt: number | null = null
let stopHistoryProgress: (() => void) | null = null
let historyMounted = true
const { open, style: panelStyle, close, toggle, onKeydown, setPanel } = useStatusPanelPopover(trigger, {
  onOpen: () => {
    now.value = Date.now()
    tick = setInterval(() => { now.value = Date.now() }, BACKGROUND_TASK_ELAPSED_TICK_MS)
  },
  onClose: () => {
    if (tick !== undefined) clearInterval(tick)
    tick = undefined
  },
})
onMounted(() => {
  void store.subscribeHistoryProgress(() => historyMounted).then(stop => {
    if (historyMounted) stopHistoryProgress = stop
    else stop()
  })
})

const current = computed(() => running.value[0] ?? queued.value[0] ?? null)
const others = computed(() => Math.max(0, running.value.length + queued.value.length - 1))
const visible = computed(() => open.value || running.value.length > 0 || queued.value.length > 0 || completed.value.length > 0)
const summary = computed(() => {
  const task = current.value
  if (task === null) {
    const latest = completed.value.at(-1)
    return latest === undefined ? copy.idle : `${label(latest)} ${copy[latest.outcome ?? 'finished'].toLocaleLowerCase()}`
  }
  return task.phase === 'queued' ? copy.announceQueued(label(task), others.value) : copy.announceRunning(label(task), others.value)
})

function label(task: { kind: BackgroundTaskKind; subject: string | null }): string {
  return copy.label(task.kind, task.subject)
}

async function openClone(task: BackgroundTask): Promise<void> {
  await store.openCompletedClone(task.id, navigation.openPath)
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
  else if (wasBusy) announce(copy.finishedAnnouncement)
})

onBeforeUnmount(() => {
  historyMounted = false
  stopHistoryProgress?.()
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
        <span v-else-if="current.kind === 'review-analysis' && current.phase === 'running'"
          data-ui="background-tasks.status-indeterminate" class="h-1 w-gc-48 shrink-0 overflow-hidden rounded-full bg-bd" aria-hidden="true">
          <span class="block h-full w-1/3 rounded-full bg-ac motion-safe:animate-pulse" />
        </span>
        <span v-if="others > 0" class="font-mono text-tx2" data-ui="background-tasks.more">{{ copy.more(others) }}</span>
      </template>
      <GcIcon v-else name="check" size="tiny" aria-hidden="true" />
    </GcButton>
    <span class="sr-only" role="status" aria-live="polite" aria-atomic="true" data-ui="background-tasks.announcement">{{ announcement }}</span>
    <GcPopover :open="open" :anchor="trigger?.getElement()" :label="copy.heading" @element="setPanel" @close="close(true)"
        :id="panelId" :aria-labelledby="headingId"
        data-ui="background-tasks.panel"
        class="fixed w-gc-392 overflow-auto p-gc-8 text-gc-12 text-tx focus:outline-none"
        :style="panelStyle"
        @keydown="onKeydown"
      >
        <GcSectionHeader :id="headingId" variant="eyebrow" :title="copy.heading" class="px-gc-4 pb-gc-6" />
        <GcEmptyState v-if="running.length === 0 && queued.length === 0 && completed.length === 0" data-ui="background-tasks.idle" icon="clock" :line="copy.idle" />
        <ul v-if="running.length > 0" :aria-label="copy.running" class="flex flex-col gap-gc-2">
          <GcBackgroundTaskRow v-for="task in running" :key="task.id" :task="task" :label="label(task)"
            :now="now" :percent="percent(task)" @cancel="store.cancel(task.id)" />
        </ul>
        <template v-if="queued.length > 0">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.queued" class="px-gc-4 pb-gc-4 pt-gc-8" />
          <ul :aria-label="copy.queued" class="flex flex-col gap-gc-2">
            <GcBackgroundTaskRow v-for="task in queued" :key="task.id" :task="task" :label="label(task)"
              :now="now" :percent="percent(task)" @cancel="store.cancel(task.id)" />
          </ul>
        </template>
        <template v-if="completed.length > 0">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.outcomes" class="px-gc-4 pb-gc-4 pt-gc-8" />
          <ul :aria-label="copy.outcomes" class="flex flex-col gap-gc-2">
          <GcBackgroundTaskRow v-for="task in completed" :key="task.id" :task="task" :label="label(task)"
            :now="now" :percent="percent(task)" :openable="canOpenCompletedClone(task)"
            @open="openClone(task)" />
          </ul>
        </template>
    </GcPopover>
  </span>
</template>
