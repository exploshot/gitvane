<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcRemoteConsentModal from '@/components/organisms/GcRemoteConsentModal.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { WORKER_COPY, WORKER_LIMITS, WORKER_SUCCESS_EXIT_CODE, workerOutcomeLabel } from '@/constants/remoteWorkers'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { buildRemoteDeploymentTarget, remoteContainedTaskAvailability } from '@/constants/remoteDeploymentConsent'

const props = defineProps<{ endpoint: string; worktreePath: string; blocked: boolean }>()
const workers = useRemoteWorkersStore()
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()
const connections = useRemoteConnectionsStore()
const profileId = ref('')
const input = ref('')
const profiles = computed(() => workers.profiles[props.endpoint])
const run = computed(() => workers.runs[props.endpoint])
const availability = computed(() => workers.bundleUnavailable[props.endpoint] === true
  ? 'missing' : connections.recordFor(props.endpoint)?.resourceBundleStatus ?? 'unknown')
const consentTarget = computed(() => {
  const connection = connections.recordFor(props.endpoint)
  return connection === null ? null : buildRemoteDeploymentTarget({
    host: connection.host, user: connection.user ?? '', port: connection.port,
  })
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => !workers.ready && workers.connectionError === null,
  repoPath: () => props.worktreePath, subject: () => WORKER_COPY.waiting,
  identityKey: () => props.endpoint, failure: () => workers.connectionError })
useBackgroundStatusTask({ kind: 'component-progress', active: () => profiles.value?.loading === true,
  repoPath: () => props.worktreePath, subject: () => WORKER_COPY.loading,
  identityKey: () => props.endpoint, failure: () => profiles.value?.error ?? null })
const pending = computed(() => workers.pending[props.endpoint] !== undefined)
const disabled = computed(() => availability.value === 'failedVerification' || availability.value === 'unknown'
  || props.blocked || !workers.ready || pending.value || profiles.value?.loading !== false || profileId.value === '' || input.value.trim() === '')
watch(() => props.endpoint, () => {
  profileId.value = ''
  input.value = ''
}, { immediate: true })
watch([() => props.endpoint, availability], ([endpoint, status]) => {
  if (status !== 'unknown' && status !== 'failedVerification' && workers.profiles[endpoint] === undefined) void workers.loadProfiles(endpoint)
}, { immediate: true })
watch(() => profiles.value?.profiles, entries => {
  if (entries !== undefined && !entries.some(profile => profile.profileId === profileId.value)) profileId.value = entries[0]?.profileId ?? ''
})
watch(() => run.value?.truncated, truncated => {
  if (truncated) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.worktreePath,
    subject: WORKER_COPY.heading, identityKey: props.endpoint }, WORKER_COPY.truncated)
}, { immediate: true })
watch(() => run.value?.error, failure => {
  if (failure) messages.add({ key: `${props.endpoint}:worker:${failure}`,
    severity: 'error', source: WORKER_COPY.heading, text: failure })
})
async function launch(): Promise<void> {
  const endpoint = props.endpoint
  const task = input.value
  const accepted = await workers.launch(endpoint, props.worktreePath, profileId.value, task)
  if (accepted && props.endpoint === endpoint && input.value === task) input.value = ''
}
async function approveConsent(): Promise<void> {
  workers.consentRequired[props.endpoint] = false
  await launch()
}
function declineConsent(): void {
  workers.consentRequired[props.endpoint] = false
}
</script>

<template>
  <section :aria-label="WORKER_COPY.heading" data-ui="remote-worker-panel" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-8">
    <GcSectionHeader variant="panel" as="h3" :title="WORKER_COPY.heading" />
    <p v-if="availability !== 'available'" data-ui="remote-worker.unavailable" role="status" class="text-tx3">{{ remoteContainedTaskAvailability(availability) }}</p>

    <GcEmptyState v-if="availability !== 'failedVerification' && profiles?.loading !== true && profiles?.error === null && profiles.profiles.length === 0" icon="warning" :line="WORKER_COPY.empty" />
    <form v-if="availability !== 'failedVerification' && profiles !== undefined && profiles.profiles.length > 0" class="flex flex-col gap-gc-8" @submit.prevent="launch">
      <GcFormField class="flex flex-col gap-gc-4" :label="WORKER_COPY.profile">
        <GcSelect v-model="profileId" :disabled="pending || blocked" surface="raised" class="p-gc-6">
          <option v-for="profile in profiles.profiles" :key="profile.profileId" :value="profile.profileId">{{ profile.label }}</option>
        </GcSelect>
      </GcFormField>
      <GcFormField class="flex flex-col gap-gc-4" :label="WORKER_COPY.task">
        <GcTextarea v-model="input" :maxlength="WORKER_LIMITS.inputBytes" :disabled="pending || blocked" surface="raised" class="p-gc-6" />
      </GcFormField>
      <p v-if="blocked" class="text-tx3">{{ WORKER_COPY.busy }}</p>
      <GcButton type="submit" :disabled="disabled">{{ WORKER_COPY.launch }}</GcButton>
    </form>
    <div v-if="run" class="flex flex-col gap-gc-4">
      <p v-if="run.outcome?.kind === 'exited' && run.outcome.code === WORKER_SUCCESS_EXIT_CODE" role="status">{{ workerOutcomeLabel(run.outcome) }}</p>
      <p v-if="run.outcome !== null && blocked" class="text-tx3">{{ WORKER_COPY.awaitingRelease }}</p>
      <pre :aria-label="WORKER_COPY.logs" tabindex="0" class="max-h-64 overflow-auto whitespace-pre-wrap break-all rounded-gc-6 bg-elev p-gc-8 font-mono text-gc-11"><span v-for="line in run.logs" :key="line.sequence" :class="line.stream === 'stderr' ? 'text-amber' : 'text-tx2'">{{ line.text }}</span></pre>
    </div>
    <GcRemoteConsentModal :open="workers.consentRequired[endpoint] === true" :target="consentTarget"
      :reapproval="true" :contained="true" @approve="approveConsent" @decline="declineConsent" />
  </section>
</template>
