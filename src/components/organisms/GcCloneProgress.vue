<script setup lang="ts">
import { computed, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { REMOTE_CLONE_COPY as copy, REMOTE_CLONE_STAGE_COPY } from '@/constants/remoteClone'
import type { CloneProgressJob } from '@/stores/remoteClone'
import type { CloneFailure } from '@/types/generated/bindings'
import { useMessagesStore } from '@/stores/messages'

const props = defineProps<{ job: CloneProgressJob, failureCopy: Record<CloneFailure, string> }>()
const emit = defineEmits<{ cancel: [] }>()

const canShowCancel = computed(() =>
  props.job.status === 'starting' || props.job.status === 'running' || props.job.status === 'cancelling')

const stageLabel = computed(() => (props.job.stage === null ? '' : REMOTE_CLONE_STAGE_COPY[props.job.stage]))
const messages = useMessagesStore()

watch(() => [props.job.jobId, props.job.status] as const, ([jobId, status]) => {
  if (status !== 'failed') return
  const key = `clone:${jobId}`
  if (messages.items.some(item => item.key === key)) return
  messages.add({ key, severity: 'error', source: copy.failureSource,
    text: props.job.failure === null ? copy.startFailed : props.failureCopy[props.job.failure],
    detail: props.job.failureDetail ?? undefined })
}, { immediate: true })

const completionMessage = computed(() => {
  if (props.job.status === 'succeeded') return copy.succeeded
  if (props.job.status === 'cancelled') return copy.cancelled
  return null
})
</script>

<template>
  <section data-ui="clone-progress" class="flex flex-col gap-gc-6">
    <dl class="grid grid-cols-[auto_1fr] gap-x-gc-8 gap-y-gc-2 text-gc-12_5">
      <dt class="text-tx3">{{ copy.url }}</dt><dd data-ui="clone-progress.url" class="truncate text-tx">{{ job.url }}</dd>
      <dt class="text-tx3">{{ copy.destination }}</dt><dd data-ui="clone-progress.destination" class="truncate font-mono text-tx">{{ job.destination }}</dd>
    </dl>

    <p v-if="job.status !== 'failed' && completionMessage === null" role="status" data-ui="clone-progress.stage" class="flex items-center gap-gc-6 text-gc-12_5 text-tx">
      <GcIcon name="spinner" size="control" class="animate-spin" />
      {{ stageLabel }}
      <span v-if="job.totalUnits !== null" data-ui="clone-progress.units">({{ job.completedUnits }}/{{ job.totalUnits }})</span>
    </p>
    <p v-else-if="completionMessage !== null" role="status" data-ui="clone-progress.terminal" class="flex items-center gap-gc-6 text-gc-12_5 text-tx">
      <GcIcon name="check" size="control" />
      {{ completionMessage }}
    </p>

    <div v-if="canShowCancel" class="flex gap-gc-8">
      <GcButton data-ui="clone-progress.cancel" variant="secondary" :disabled="job.status === 'cancelling'" @click="emit('cancel')">
        {{ job.status === 'cancelling' ? copy.cancelling : copy.cancelClone }}
      </GcButton>
    </div>
  </section>
</template>
