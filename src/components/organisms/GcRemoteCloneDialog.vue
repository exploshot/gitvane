<script setup lang="ts">
import { computed, ref, useId } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  isCloneDestinationCandidate, isCloneUrlCandidate, REMOTE_CLONE_COPY as copy,
  REMOTE_CLONE_FAILURE_COPY, REMOTE_CLONE_STAGE_COPY, remoteCloneErrorMessage,
} from '@/constants/remoteClone'
import { useRemoteCloneStore } from '@/stores/remoteClone'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{ sessionId: string; incarnation: string; showTrigger?: boolean }>(), { showTrigger: true })

const clones = useRemoteCloneStore()

const open = ref(false)
const url = ref('')
const destination = ref('')
const jobId = ref<string | null>(null)

const urlInputId = `remote-clone-url-${useId()}`
const destinationInputId = `remote-clone-destination-${useId()}`

const job = computed(() => jobId.value === null ? null : clones.jobFor(jobId.value))
const urlValid = computed(() => isCloneUrlCandidate(url.value))
const destinationValid = computed(() => isCloneDestinationCandidate(destination.value))
const canSubmit = computed(() => urlValid.value && destinationValid.value && !clones.starting && job.value === null)
const canShowCancel = computed(() => job.value !== null
  && (job.value.status === 'starting' || job.value.status === 'running' || job.value.status === 'cancelling'))

const stageLabel = computed(() => {
  const stage = job.value?.stage ?? null
  return stage === null ? '' : REMOTE_CLONE_STAGE_COPY[stage]
})

const terminalMessage = computed(() => {
  if (job.value === null) return null
  if (job.value.status === 'succeeded') return copy.succeeded
  if (job.value.status === 'cancelled') return copy.cancelled
  if (job.value.status === 'failed') {
    return job.value.failure === null ? copy.startFailed : REMOTE_CLONE_FAILURE_COPY[job.value.failure]
  }
  return null
})

function resetForm(): void {
  url.value = ''
  destination.value = ''
  jobId.value = null
  clones.startError = null
}

function show(): void {
  resetForm()
  open.value = true
}

function close(): void {
  open.value = false
}

async function submit(): Promise<void> {
  if (!canSubmit.value) return
  const startedJobId = await clones.startClone(props.sessionId, props.incarnation, { url: url.value, destination: destination.value })
  if (startedJobId !== null) jobId.value = startedJobId
}

async function cancel(): Promise<void> {
  if (job.value === null) return
  await clones.cancelClone(job.value.jobId)
}

defineExpose({ show, close })
</script>

<template>
  <GcButton v-if="showTrigger" v-bind="$attrs" data-ui="remote-clone.trigger" :title="copy.triggerLabel" :aria-label="copy.triggerLabel" @click="show">
    <GcIcon name="clone" size="control" />
    {{ copy.trigger }}
  </GcButton>
  <GcModal :open="open" :title="copy.dialogTitle" @close="close">
    <div class="flex w-gc-300 max-w-full min-w-0 flex-col gap-gc-16" data-ui="remote-clone.body">
      <template v-if="job === null">
        <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="urlInputId">
          {{ copy.url }}
          <input
            :id="urlInputId" v-model.trim="url" type="text" data-ui="remote-clone.url"
            :placeholder="copy.urlPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
          >
        </label>
        <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="destinationInputId">
          {{ copy.destination }}
          <input
            :id="destinationInputId" v-model.trim="destination" type="text" data-ui="remote-clone.destination"
            :placeholder="copy.destinationPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
          >
        </label>

        <p v-if="url.length > 0 && !urlValid" role="alert" data-ui="remote-clone.url-invalid" class="text-gc-12 text-red">{{ copy.urlInvalid }}</p>
        <p v-if="destination.length > 0 && !destinationValid" role="alert" data-ui="remote-clone.destination-invalid" class="text-gc-12 text-red">
          {{ copy.destinationInvalid }}
        </p>
        <p v-if="clones.startError !== null" role="alert" data-ui="remote-clone.start-error" class="text-gc-12 text-red">
          {{ remoteCloneErrorMessage(clones.startError.remoteClone?.code, clones.startError.message) }}
        </p>

        <div class="flex gap-gc-8">
          <GcButton data-ui="remote-clone.close" variant="secondary" @click="close">{{ copy.close }}</GcButton>
          <GcButton
            data-ui="remote-clone.start" variant="primary" :disabled="!canSubmit"
            :aria-busy="clones.starting" @click="submit"
          >
            <GcIcon v-if="clones.starting" name="spinner" size="control" class="animate-spin" />
            {{ clones.starting ? copy.starting : copy.start }}
          </GcButton>
        </div>
      </template>

      <template v-else>
        <section data-ui="remote-clone.progress" class="flex flex-col gap-gc-6">
          <dl class="grid grid-cols-[auto_1fr] gap-x-gc-8 gap-y-gc-2 text-gc-12_5">
            <dt class="text-tx3">{{ copy.url }}</dt><dd data-ui="remote-clone.progress-url" class="truncate text-tx">{{ job.url }}</dd>
            <dt class="text-tx3">{{ copy.destination }}</dt><dd data-ui="remote-clone.progress-destination" class="truncate font-mono text-tx">{{ job.destination }}</dd>
          </dl>

          <p v-if="terminalMessage === null" role="status" data-ui="remote-clone.stage" class="flex items-center gap-gc-6 text-gc-12_5 text-tx">
            <GcIcon name="spinner" size="control" class="animate-spin" />
            {{ stageLabel }}
            <span v-if="job.totalUnits !== null" data-ui="remote-clone.units">({{ job.completedUnits }}/{{ job.totalUnits }})</span>
          </p>
          <p
            v-else role="status" data-ui="remote-clone.terminal"
            :class="job.status === 'failed' ? 'text-red' : 'text-tx'" class="flex items-center gap-gc-6 text-gc-12_5"
          >
            <GcIcon :name="job.status === 'failed' ? 'failed' : 'check'" size="control" />
            {{ terminalMessage }}
          </p>
          <p v-if="job.status === 'failed' && job.failureDetail !== null" data-ui="remote-clone.terminal-detail" class="text-gc-12 text-tx2">
            {{ job.failureDetail }}
          </p>
        </section>

        <div class="flex gap-gc-8">
          <GcButton data-ui="remote-clone.close" variant="secondary" @click="close">{{ copy.close }}</GcButton>
          <GcButton
            v-if="canShowCancel" data-ui="remote-clone.cancel" variant="secondary"
            :disabled="job.status === 'cancelling'" @click="cancel"
          >
            {{ job.status === 'cancelling' ? copy.cancelling : copy.cancelClone }}
          </GcButton>
        </div>
      </template>
    </div>
  </GcModal>
</template>
