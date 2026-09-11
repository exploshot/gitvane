<script setup lang="ts">
import { computed, ref, useId } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcCloneProgress from '@/components/molecules/GcCloneProgress.vue'
import { CLONE_MODAL_COPY } from '@/constants/clone'
import {
  isCloneDestinationCandidate, isCloneUrlCandidate, REMOTE_CLONE_COPY as remoteCopy, remoteCloneErrorMessage,
} from '@/constants/remoteClone'
import { useRemoteCloneStore } from '@/stores/remoteClone'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { CloneTab } from '@/constants/clone'

const emit = defineEmits<{ 'connect-remote': [] }>()

const clones = useRemoteCloneStore()
const connections = useRemoteConnectionsStore()

const open = ref(false)
const tab = ref<CloneTab>('local')
const url = ref('')
const destination = ref('')
const jobId = ref<string | null>(null)

const urlInputId = `clone-url-${useId()}`
const destinationInputId = `clone-destination-${useId()}`

const activeConnection = computed(() => {
  const records = Object.values(connections.connections)
  return records.find((record) => record.health.status === 'connected') ?? records[0] ?? null
})

const job = computed(() => (jobId.value === null ? null : clones.jobFor(jobId.value)))
const urlValid = computed(() => isCloneUrlCandidate(url.value))
const destinationValid = computed(() => isCloneDestinationCandidate(destination.value))
const canStartRemoteClone = computed(() =>
  urlValid.value && destinationValid.value && !clones.starting && job.value === null && activeConnection.value !== null)

function resetForm(): void {
  url.value = ''
  destination.value = ''
  jobId.value = null
  clones.startError = null
}

function show(): void {
  resetForm()
  tab.value = 'local'
  open.value = true
}

function close(): void {
  open.value = false
}

function selectTab(next: CloneTab): void {
  tab.value = next
}

async function startRemote(): Promise<void> {
  const connection = activeConnection.value
  if (connection === null || !canStartRemoteClone.value) return
  const startedJobId = await clones.startClone(connection.sessionId, connection.incarnation, { url: url.value, destination: destination.value })
  if (startedJobId !== null) jobId.value = startedJobId
}

async function cancelRemote(): Promise<void> {
  if (job.value === null) return
  await clones.cancelClone(job.value.jobId)
}

function requestRemoteConnect(): void {
  emit('connect-remote')
}

defineExpose({ show, close })
</script>

<template>
  <GcModal :open="open" :title="CLONE_MODAL_COPY.title" @close="close">
    <div class="flex w-gc-320 max-w-full min-w-0 flex-col gap-gc-16" data-ui="clone-modal.body">
      <div role="tablist" :aria-label="CLONE_MODAL_COPY.title" class="flex gap-gc-4 border-b border-bd">
        <button
          type="button" role="tab" :aria-selected="tab === 'local'" data-ui="clone-modal.tab-local"
          class="px-gc-12 py-gc-6 text-gc-12_5 font-semibold text-tx2 aria-selected:border-b-2 aria-selected:border-ac aria-selected:text-tx"
          @click="selectTab('local')"
        >
          {{ CLONE_MODAL_COPY.tabLocal }}
        </button>
        <button
          type="button" role="tab" :aria-selected="tab === 'remote'" data-ui="clone-modal.tab-remote"
          class="px-gc-12 py-gc-6 text-gc-12_5 font-semibold text-tx2 aria-selected:border-b-2 aria-selected:border-ac aria-selected:text-tx"
          @click="selectTab('remote')"
        >
          {{ CLONE_MODAL_COPY.tabRemote }}
        </button>
      </div>

      <div v-if="tab === 'local'" role="tabpanel" data-ui="clone-modal.panel-local" class="flex flex-col gap-gc-16">
        <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="urlInputId">
          {{ CLONE_MODAL_COPY.sourceUrlLabel }}
          <input
            :id="urlInputId" v-model.trim="url" type="text" data-ui="clone-modal.local-url"
            :placeholder="remoteCopy.urlPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
          >
        </label>
        <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="destinationInputId">
          {{ CLONE_MODAL_COPY.destinationLabel }}
          <input
            :id="destinationInputId" v-model.trim="destination" type="text" data-ui="clone-modal.local-destination"
            :placeholder="remoteCopy.destinationPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
          >
        </label>
        <p data-ui="clone-modal.local-unavailable" class="text-gc-12 text-tx2">{{ CLONE_MODAL_COPY.localUnavailable }}</p>
        <div class="flex gap-gc-8">
          <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
          <GcButton data-ui="clone-modal.local-start" variant="primary" disabled :title="CLONE_MODAL_COPY.localUnavailable">
            {{ remoteCopy.start }}
          </GcButton>
        </div>
      </div>

      <div v-else role="tabpanel" data-ui="clone-modal.panel-remote" class="flex flex-col gap-gc-16">
        <template v-if="activeConnection === null">
          <p data-ui="clone-modal.remote-no-session" class="text-gc-12_5 text-tx2">{{ CLONE_MODAL_COPY.remoteNoSession }}</p>
          <div class="flex gap-gc-8">
            <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
            <GcButton data-ui="clone-modal.remote-connect" variant="primary" @click="requestRemoteConnect">
              {{ CLONE_MODAL_COPY.remoteConnectAction }}
            </GcButton>
          </div>
        </template>

        <template v-else-if="job === null">
          <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="`${urlInputId}-remote`">
            {{ CLONE_MODAL_COPY.sourceUrlLabel }}
            <input
              :id="`${urlInputId}-remote`" v-model.trim="url" type="text" data-ui="clone-modal.remote-url"
              :placeholder="remoteCopy.urlPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="`${destinationInputId}-remote`">
            {{ CLONE_MODAL_COPY.destinationLabel }}
            <input
              :id="`${destinationInputId}-remote`" v-model.trim="destination" type="text" data-ui="clone-modal.remote-destination"
              :placeholder="remoteCopy.destinationPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>

          <p v-if="url.length > 0 && !urlValid" role="alert" data-ui="clone-modal.remote-url-invalid" class="text-gc-12 text-red">{{ remoteCopy.urlInvalid }}</p>
          <p v-if="destination.length > 0 && !destinationValid" role="alert" data-ui="clone-modal.remote-destination-invalid" class="text-gc-12 text-red">
            {{ remoteCopy.destinationInvalid }}
          </p>
          <p v-if="clones.startError !== null" role="alert" data-ui="clone-modal.remote-start-error" class="text-gc-12 text-red">
            {{ remoteCloneErrorMessage(clones.startError.remoteClone?.code, clones.startError.message) }}
          </p>

          <div class="flex gap-gc-8">
            <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
            <GcButton
              data-ui="clone-modal.remote-start" variant="primary" :disabled="!canStartRemoteClone"
              :aria-busy="clones.starting" @click="startRemote"
            >
              <GcIcon v-if="clones.starting" name="spinner" size="control" class="animate-spin" />
              {{ clones.starting ? remoteCopy.starting : remoteCopy.start }}
            </GcButton>
          </div>
        </template>

        <template v-else>
          <GcCloneProgress :job="job" @cancel="cancelRemote" />
          <div class="flex gap-gc-8">
            <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
          </div>
        </template>
      </div>
    </div>
  </GcModal>
</template>
