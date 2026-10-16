<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { BACKGROUND_TASK_COPY as copy, BACKGROUND_TASK_PERCENT } from '@/constants/backgroundTasks'
import { LOCAL_CLONE_COPY } from '@/constants/localClone'
import { repositoryDisplay, repositoryTabLabel } from '@/composables/useRepositoryPath'
import type { BackgroundTask } from '@/stores/backgroundTasks'

defineProps<{
  task: BackgroundTask
  label: string
  now: number
  percent: number | null
  openable?: boolean
}>()
const emit = defineEmits<{ cancel: []; open: [] }>()
const terminalIcon = {
  finished: 'check',
  cancelled: 'close',
  failed: 'failed',
} as const
</script>

<template>
  <li v-if="task.outcome !== null" data-ui="background-tasks.completed-task"
    class="flex min-w-0 items-center gap-gc-6 rounded-gc-4 px-gc-4 py-gc-6">
    <GcIcon :name="terminalIcon[task.outcome]" size="tiny" aria-hidden="true" />
    <span class="min-w-0 flex-1 truncate" data-ui="background-tasks.task-label">{{ label }}</span>
    <span class="shrink-0 text-tx3" data-ui="background-tasks.outcome">{{ copy[task.outcome] }}</span>
    <GcButton v-if="openable" size="compact" type="button" data-ui="background-tasks.open-clone"
      @click="emit('open')">{{ LOCAL_CLONE_COPY.open }}</GcButton>
  </li>
  <li v-else-if="task.phase === 'running'" data-ui="background-tasks.task" class="flex flex-col gap-gc-4 rounded-gc-4 px-gc-4 py-gc-6">
    <div class="flex min-w-0 items-center gap-gc-6">
      <GcIcon name="spinner" size="tiny" class="motion-safe:animate-spin text-ac" aria-hidden="true" />
      <span class="min-w-0 flex-1 truncate" data-ui="background-tasks.task-label">{{ label }}</span>
      <span class="shrink-0 font-mono text-tx3" data-ui="background-tasks.elapsed">{{ copy.elapsed(now - task.startedAt) }}</span>
      <span v-if="task.queuedWaitMs !== null" class="shrink-0 font-mono text-tx3" data-ui="background-tasks.queued-wait">{{ copy.waited(task.queuedWaitMs) }}</span>
      <GcButton size="compact" v-if="task.cancel !== null" type="button" data-ui="background-tasks.cancel" class="shrink-0"
        :disabled="task.cancelling" :aria-label="copy.cancelTask(label)" @click="emit('cancel')"
      >{{ task.cancelling ? copy.cancelling : copy.cancel }}</GcButton>
    </div>
    <span v-if="task.detail !== null" class="truncate font-mono text-gc-11 text-tx2" :title="task.detail" data-ui="background-tasks.detail">{{ task.detail }}</span>
    <span v-if="task.repoPath !== null" class="truncate text-gc-11 text-tx3" :title="repositoryDisplay(task.repoPath).displayPath" data-ui="background-tasks.repository">{{ repositoryTabLabel(task.repoPath) }}</span>
    <span v-else-if="task.subject !== null" class="truncate text-gc-11 text-tx3" data-ui="background-tasks.repository">{{ task.subject }}</span>
    <span v-if="percent !== null" role="progressbar" :aria-label="copy.progress(label)"
      :aria-valuemin="0" :aria-valuemax="BACKGROUND_TASK_PERCENT" :aria-valuenow="percent"
      :aria-valuetext="copy.percent(percent)" data-ui="background-tasks.progress" class="flex items-center gap-gc-6"
    >
      <span class="h-1 flex-1 overflow-hidden rounded-full bg-bd" aria-hidden="true">
        <span class="block h-full rounded-full bg-ac" :style="{ width: `${percent}%` }" />
      </span>
      <span class="shrink-0 font-mono text-gc-11 text-tx3" aria-hidden="true">{{ copy.percent(percent) }}</span>
      <span v-if="task.progress !== null" class="shrink-0 font-mono text-gc-11 text-tx3" data-ui="background-tasks.count">{{ copy.count(task.progress.completed, task.progress.total) }}</span>
    </span>
    <span v-else-if="task.kind === 'review-analysis'" role="progressbar" :aria-label="copy.progress(label)"
      :aria-valuemin="0" :aria-valuemax="BACKGROUND_TASK_PERCENT" data-ui="background-tasks.indeterminate"
      class="h-1 overflow-hidden rounded-full bg-bd">
      <span class="block h-full w-1/3 rounded-full bg-ac motion-safe:animate-pulse" aria-hidden="true" />
    </span>
  </li>
  <li v-else data-ui="background-tasks.queued-task" class="flex min-w-0 items-center gap-gc-6 rounded-gc-4 px-gc-4 py-gc-6">
    <span class="min-w-0 flex-1 truncate">{{ label }}</span>
    <span class="shrink-0 font-mono text-tx3">{{ copy.elapsed(now - task.queuedAt) }}</span>
    <GcButton size="compact" v-if="task.cancel !== null" type="button" data-ui="background-tasks.cancel" class="shrink-0"
      :disabled="task.cancelling" :aria-label="copy.cancelTask(label)" @click="emit('cancel')"
    >{{ task.cancelling ? copy.cancelling : copy.cancel }}</GcButton>
  </li>
</template>
