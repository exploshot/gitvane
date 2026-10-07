<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { WORKER_COPY, WORKER_LIMITS, WORKER_SUCCESS_EXIT_CODE, workerOutcomeLabel } from '@/constants/remoteWorkers'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'

const props = defineProps<{ endpoint: string; worktreePath: string; blocked: boolean }>()
const workers = useRemoteWorkersStore()
const profileId = ref('')
const input = ref('')
const profiles = computed(() => workers.profiles[props.endpoint])
const run = computed(() => workers.runs[props.endpoint])
useBackgroundStatusTask({ kind: 'component-progress', active: () => !workers.ready && workers.connectionError === null,
  repoPath: () => props.worktreePath, subject: () => WORKER_COPY.waiting,
  identityKey: () => props.endpoint, failure: () => workers.connectionError })
useBackgroundStatusTask({ kind: 'component-progress', active: () => profiles.value?.loading === true,
  repoPath: () => props.worktreePath, subject: () => WORKER_COPY.loading,
  identityKey: () => props.endpoint, failure: () => profiles.value?.error ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => run.value !== undefined && run.value.outcome === null && run.value.error === null,
  repoPath: () => props.worktreePath, subject: () => WORKER_COPY.running,
  identityKey: () => props.endpoint, failure: () => {
    const outcome = run.value?.outcome
    const error = run.value?.error ?? null
    if (error !== null) return error
    return outcome !== null && outcome !== undefined && (outcome.kind !== 'exited' || outcome.code !== WORKER_SUCCESS_EXIT_CODE)
      ? workerOutcomeLabel(outcome) : null
  } })
const pending = computed(() => workers.pending[props.endpoint] !== undefined)
const error = computed(() => workers.launchErrors[props.endpoint] ?? profiles.value?.error ?? run.value?.error ?? null)
const disabled = computed(() => props.blocked || !workers.ready || pending.value || profiles.value?.loading !== false || profileId.value === '' || input.value.trim() === '')
watch(() => props.endpoint, endpoint => {
  profileId.value = ''
  input.value = ''
  void workers.loadProfiles(endpoint)
}, { immediate: true })
watch(() => profiles.value?.profiles, entries => {
  if (entries !== undefined && !entries.some(profile => profile.profileId === profileId.value)) profileId.value = entries[0]?.profileId ?? ''
})
async function launch(): Promise<void> {
  const endpoint = props.endpoint
  const task = input.value
  const accepted = await workers.launch(endpoint, props.worktreePath, profileId.value, task)
  if (accepted && props.endpoint === endpoint && input.value === task) input.value = ''
}
</script>

<template>
  <section :aria-label="WORKER_COPY.heading" data-ui="remote-worker-panel" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-8">
    <h3 class="font-semibold">{{ WORKER_COPY.heading }}</h3>
    <p v-if="!workers.ready && workers.connectionError" role="alert" class="text-red">{{ workers.connectionError }}</p>
    <p v-if="profiles?.loading !== true && profiles?.error === null && profiles.profiles.length === 0" class="text-tx3">{{ WORKER_COPY.empty }}</p>
    <form v-if="profiles !== undefined && profiles.profiles.length > 0" class="flex flex-col gap-gc-8" @submit.prevent="launch">
      <label class="flex flex-col gap-gc-4">{{ WORKER_COPY.profile }}
        <select v-model="profileId" :disabled="pending || blocked" class="rounded-gc-6 border border-bd bg-elev p-gc-6">
          <option v-for="profile in profiles.profiles" :key="profile.profileId" :value="profile.profileId">{{ profile.label }}</option>
        </select>
      </label>
      <label class="flex flex-col gap-gc-4">{{ WORKER_COPY.task }}
        <textarea v-model="input" :maxlength="WORKER_LIMITS.inputBytes" :disabled="pending || blocked" class="rounded-gc-6 border border-bd bg-elev p-gc-6" />
      </label>
      <p v-if="blocked" class="text-tx3">{{ WORKER_COPY.busy }}</p>
      <GcButton type="submit" :disabled="disabled">{{ pending ? WORKER_COPY.starting : WORKER_COPY.launch }}</GcButton>
    </form>
    <p v-if="error" role="alert" class="text-red">{{ error }}</p>
    <div v-if="run" class="flex flex-col gap-gc-4">
      <p v-if="run.outcome !== null" role="status">{{ workerOutcomeLabel(run.outcome) }}</p>
      <p v-if="run.outcome !== null && blocked" class="text-tx3">{{ WORKER_COPY.awaitingRelease }}</p>
      <p v-if="run.truncated" role="status" class="text-amber">{{ WORKER_COPY.truncated }}</p>
      <pre :aria-label="WORKER_COPY.logs" tabindex="0" class="max-h-64 overflow-auto whitespace-pre-wrap break-all rounded-gc-6 bg-elev p-gc-8 font-mono text-gc-11"><span v-for="line in run.logs" :key="line.sequence" :class="line.stream === 'stderr' ? 'text-amber' : 'text-tx2'">{{ line.text }}</span></pre>
    </div>
  </section>
</template>
