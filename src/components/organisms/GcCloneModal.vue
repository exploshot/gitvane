<script setup lang="ts">
import { computed, ref, useId } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import { commands } from '@/types/generated/bindings'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcCloneProgress from '@/components/molecules/GcCloneProgress.vue'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { onTablistKeydown } from '@/composables/useTablistKeyboard'
import { CLONE_MODAL_COPY, CLONE_TAB_LABELS, CLONE_TABS, localCloneDestination, localCloneDirectoryName } from '@/constants/clone'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_FAILURE_COPY } from '@/constants/localClone'
import {
  isCloneDestinationCandidate, isCloneUrlCandidate, REMOTE_CLONE_COPY as remoteCopy, REMOTE_CLONE_FAILURE_COPY,
  remoteCloneErrorMessage,
} from '@/constants/remoteClone'
import { useLocalCloneStore } from '@/stores/localClone'
import { useRemoteCloneStore } from '@/stores/remoteClone'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { CloneTab } from '@/constants/clone'

const emit = defineEmits<{ 'connect-remote': [] }>()

const clones = useRemoteCloneStore()
const localClones = useLocalCloneStore()
const connections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()

const open = ref(false)
const tab = ref<CloneTab>('local')
const url = ref('')
const destination = ref('')
const jobId = ref<string | null>(null)
const localJobId = ref<string | null>(null)
const openingLocal = ref(false)
const localOpenError = ref<string | null>(null)
const browseError = ref<string | null>(null)
const browsing = ref(false)
let dialogGeneration = 0

const urlInputId = `clone-url-${useId()}`
const destinationInputId = `clone-destination-${useId()}`

const activeConnection = computed(() => {
  const records = Object.values(connections.connections)
  return records.find((record) => record.health.status === 'connected') ?? records[0] ?? null
})

const job = computed(() => (jobId.value === null ? null : clones.jobFor(jobId.value)))
const localJob = computed(() => (localJobId.value === null ? null : localClones.jobFor(localJobId.value)))
const cancelError = computed(() => (jobId.value === null ? null : clones.cancelErrorFor(jobId.value)))
const localCancelError = computed(() => (localJobId.value === null ? null : localClones.cancelErrorFor(localJobId.value)))
const urlValid = computed(() => isCloneUrlCandidate(url.value))
const destinationValid = computed(() => isCloneDestinationCandidate(destination.value))
const localDirectoryName = computed(() => localCloneDirectoryName(url.value))
const canStartRemoteClone = computed(() =>
  urlValid.value && destinationValid.value && !clones.starting && job.value === null && activeConnection.value !== null)
const canStartLocalClone = computed(() =>
  urlValid.value && destinationValid.value && !localClones.starting && localJob.value === null)

function resetForm(): void {
  url.value = ''
  destination.value = ''
  jobId.value = null
  localJobId.value = null
  clones.startError = null
  localClones.startError = null
  localOpenError.value = null
  browseError.value = null
}

function show(): void {
  dialogGeneration += 1
  resetForm()
  tab.value = 'local'
  open.value = true
}

function reopenOnRemoteTab(): void {
  dialogGeneration += 1
  tab.value = 'remote'
  open.value = true
}

function close(): void {
  dialogGeneration += 1
  open.value = false
}

function selectTab(next: CloneTab): void {
  tab.value = next
}

async function browseLocalDestination(): Promise<void> {
  if (browsing.value || localDirectoryName.value === null) return
  const requestGeneration = dialogGeneration
  browsing.value = true
  browseError.value = null
  try {
    const result = await commands.pickCloneDestination()
    if (requestGeneration !== dialogGeneration || tab.value !== 'local') return
    if (result.status === 'error') {
      browseError.value = result.error.message
      return
    }
    if (result.data !== null) {
      const name = localDirectoryName.value
      if (name !== null) destination.value = localCloneDestination(result.data, name)
    }
  } catch (reason: unknown) {
    if (requestGeneration === dialogGeneration && tab.value === 'local') {
      browseError.value = errorMessage(reason, CLONE_MODAL_COPY.browseFailed)
    }
  } finally {
    browsing.value = false
  }
}

async function startRemote(): Promise<void> {
  const connection = activeConnection.value
  if (connection === null || !canStartRemoteClone.value) return
  const requestGeneration = dialogGeneration
  const startedJobId = await clones.startClone(connection.sessionId, connection.incarnation, { url: url.value, destination: destination.value })
  if (startedJobId !== null && requestGeneration === dialogGeneration) jobId.value = startedJobId
}

async function cancelRemote(): Promise<void> {
  if (job.value === null) return
  await clones.cancelClone(job.value.jobId)
}

async function startLocal(): Promise<void> {
  if (!canStartLocalClone.value) return
  const requestGeneration = dialogGeneration
  const startedJobId = await localClones.startClone({ url: url.value, destination: destination.value })
  if (startedJobId !== null && requestGeneration === dialogGeneration) localJobId.value = startedJobId
}

async function cancelLocal(): Promise<void> {
  if (localJob.value === null) return
  await localClones.cancelClone(localJob.value.jobId)
}

async function openLocal(): Promise<void> {
  if (localJob.value?.status !== 'succeeded' || openingLocal.value) return
  const requestGeneration = dialogGeneration
  openingLocal.value = true
  localOpenError.value = null
  try {
    const opened = await navigation.openPath(localJob.value.destination)
    if (requestGeneration !== dialogGeneration) return
    if (opened.status === 'unavailable') localOpenError.value = opened.error?.message ?? LOCAL_CLONE_COPY.openFailed
    else close()
  } catch (reason: unknown) {
    if (requestGeneration === dialogGeneration) {
      localOpenError.value = errorMessage(reason, LOCAL_CLONE_COPY.openFailed)
    }
  } finally {
    openingLocal.value = false
  }
}

function requestRemoteConnect(): void {
  clones.requestRemoteConnectReturn()
  close()
  emit('connect-remote')
}

defineExpose({ show, close, reopenOnRemoteTab })
</script>

<template>
  <GcModal :open="open" :title="CLONE_MODAL_COPY.title" @close="close">
    <div class="flex w-gc-320 max-w-full min-w-0 flex-col gap-gc-16" data-ui="clone-modal.body">
      <div role="tablist" :aria-label="CLONE_MODAL_COPY.title" class="flex gap-gc-4 border-b border-bd" @keydown="onTablistKeydown">
        <button
          v-for="tabId in CLONE_TABS" :key="tabId"
          type="button" role="tab" :aria-selected="tab === tabId" :tabindex="tab === tabId ? 0 : -1" :data-ui="`clone-modal.tab-${tabId}`"
          class="px-gc-12 py-gc-6 text-gc-12_5 font-semibold text-tx2 aria-selected:border-b-2 aria-selected:border-ac aria-selected:text-tx"
          @click="selectTab(tabId)"
        >
          {{ CLONE_TAB_LABELS[tabId] }}
        </button>
      </div>

      <div v-if="tab === 'local'" role="tabpanel" data-ui="clone-modal.panel-local" class="flex flex-col gap-gc-16">
        <p v-if="localClones.listenerError !== null" role="alert" data-ui="clone-modal.local-listener-error" class="text-gc-12 text-red">
          {{ localClones.listenerError }}
        </p>
        <template v-if="localJob === null">
          <label class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2" :for="urlInputId">
            {{ CLONE_MODAL_COPY.sourceUrlLabel }}
            <input
              :id="urlInputId" v-model.trim="url" type="text" data-ui="clone-modal.local-url"
              :placeholder="remoteCopy.urlPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <div class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2">
            <label :for="destinationInputId">{{ CLONE_MODAL_COPY.destinationLabel }}</label>
            <div class="flex gap-gc-8">
              <input
                :id="destinationInputId" v-model.trim="destination" type="text" data-ui="clone-modal.local-destination"
                :placeholder="LOCAL_CLONE_COPY.destinationPlaceholder" class="min-w-0 flex-1 rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
              >
              <GcButton data-ui="clone-modal.local-browse" variant="secondary" :disabled="browsing || localDirectoryName === null" @click="browseLocalDestination">
                {{ CLONE_MODAL_COPY.browse }}
              </GcButton>
            </div>
          </div>

          <p v-if="url.length > 0 && !urlValid" role="alert" data-ui="clone-modal.local-url-invalid" class="text-gc-12 text-red">{{ remoteCopy.urlInvalid }}</p>
          <p v-if="destination.length > 0 && !destinationValid" role="alert" data-ui="clone-modal.local-destination-invalid" class="text-gc-12 text-red">
            {{ LOCAL_CLONE_COPY.destinationInvalid }}
          </p>
          <p v-if="browseError !== null" role="alert" data-ui="clone-modal.local-browse-error" class="text-gc-12 text-red">{{ browseError }}</p>
          <p v-if="localClones.startError !== null" role="alert" data-ui="clone-modal.local-start-error" class="text-gc-12 text-red">
            {{ remoteCloneErrorMessage(localClones.startError.remoteClone?.code, localClones.startError.message) }}
          </p>

          <div class="flex gap-gc-8">
            <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
            <GcButton
              data-ui="clone-modal.local-start" variant="primary" :disabled="!canStartLocalClone"
              :aria-busy="localClones.starting" @click="startLocal"
            >
              <GcIcon v-if="localClones.starting" name="spinner" size="control" class="animate-spin" />
              {{ localClones.starting ? remoteCopy.starting : remoteCopy.start }}
            </GcButton>
          </div>
        </template>

        <template v-else>
          <GcCloneProgress :job="localJob" :failure-copy="LOCAL_CLONE_FAILURE_COPY" @cancel="cancelLocal" />
          <p v-if="localCancelError !== null" role="alert" data-ui="clone-modal.local-cancel-error" class="text-gc-12 text-red">{{ localCancelError.message }}</p>
          <p v-if="localOpenError !== null" role="alert" data-ui="clone-modal.local-open-error" class="text-gc-12 text-red">{{ localOpenError }}</p>
          <div class="flex gap-gc-8">
            <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
            <GcButton
              v-if="localJob.status === 'succeeded'" data-ui="clone-modal.local-open" variant="primary"
              :disabled="openingLocal" @click="openLocal"
            >{{ LOCAL_CLONE_COPY.open }}</GcButton>
          </div>
        </template>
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
          <GcCloneProgress :job="job" :failure-copy="REMOTE_CLONE_FAILURE_COPY" @cancel="cancelRemote" />
          <p v-if="cancelError !== null" role="alert" data-ui="clone-modal.remote-cancel-error" class="text-gc-12 text-red">{{ cancelError.message }}</p>
          <div class="flex gap-gc-8">
            <GcButton data-ui="clone-modal.close" variant="secondary" @click="close">{{ remoteCopy.close }}</GcButton>
          </div>
        </template>
      </div>
    </div>
  </GcModal>
</template>
