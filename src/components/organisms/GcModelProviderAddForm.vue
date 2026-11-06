<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { ref } from 'vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_ENDPOINT_PREFIX, MODEL_PROVIDER_MIN_CONCURRENCY, MODEL_PROVIDER_TOOL_LABELS } from '@/constants/settings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { AccountProfile, AccountToolKind } from '@/types/generated/bindings'

const props = defineProps<{ lane: 'apiKey' | 'local'; busy: boolean }>()
const emit = defineEmits<{ add: [profile: AccountProfile] }>()
const tool = ref<AccountToolKind>('codex')
const label = ref('')
const reference = ref('')
const concurrency = ref(String(MODEL_PROVIDER_MIN_CONCURRENCY))
const tasks = useBackgroundTasksStore()
const tools = [
  { value: 'claude_code', label: MODEL_PROVIDER_TOOL_LABELS.claude_code },
  { value: 'codex', label: MODEL_PROVIDER_TOOL_LABELS.codex },
] as const

function add(): void {
  const name = label.value.trim()
  const credentialValue = reference.value.trim()
  if (!name || !credentialValue) return
  const concurrencyCap = Number(concurrency.value)
  if (!Number.isSafeInteger(concurrencyCap) || concurrencyCap < MODEL_PROVIDER_MIN_CONCURRENCY) {
    tasks.recordFailure({ kind: 'component-progress', subject: copy.saveAccount,
      identityKey: `${props.lane}:concurrency` }, copy.invalidConcurrency, null, true)
    return
  }
  if (props.lane === 'local' && (credentialValue.length <= MODEL_PROVIDER_ENDPOINT_PREFIX.length
    || !credentialValue.startsWith(MODEL_PROVIDER_ENDPOINT_PREFIX))) {
    tasks.recordFailure({ kind: 'component-progress', subject: copy.saveAccount,
      identityKey: `${props.lane}:endpoint` }, copy.invalidEndpoint, null, true)
    return
  }
  const credential: AccountProfile['credential'] = props.lane === 'apiKey'
    ? { lane: 'api_key', handle: credentialValue }
    : { lane: 'endpoint', url: credentialValue }
  const now = Math.floor(Date.now() / MILLISECONDS_PER_SECOND)
  emit('add', {
    id: crypto.randomUUID(), tool: tool.value, label: name, credential,
    enabled: true, concurrencyCap,
    createdAtUnixSeconds: now, updatedAtUnixSeconds: now,
  })
}
</script>

<template>
  <form class="model-provider-add" data-model-provider-add-form @submit.prevent="add">
    <GcFormField :label="copy.tool"><GcSelect variant="settings" v-model="tool" :label="copy.tool" :options="tools" :disabled="busy" data-model-provider-tool /></GcFormField>
    <GcFormField required :label="copy.accountLabel"><GcTextInput variant="settings" v-model="label" :label="copy.accountLabel" :disabled="busy" required data-model-provider-label /></GcFormField>
    <GcFormField required v-if="lane === 'apiKey'" :label="copy.credentialReference"><GcTextInput variant="settings" v-model="reference" mono :label="copy.credentialReference" :disabled="busy" required data-model-provider-reference /></GcFormField>
    <GcFormField required v-if="lane === 'local'" :label="copy.endpoint"><GcTextInput variant="settings" v-model="reference" mono :label="copy.endpoint" type="url" :disabled="busy" required data-model-provider-endpoint /></GcFormField>
    <GcFormField required :label="copy.maxParallelRuns"><GcTextInput variant="settings" v-model="concurrency" :label="copy.maxParallelRuns" type="number" :min="MODEL_PROVIDER_MIN_CONCURRENCY" step="1" :disabled="busy" required data-model-provider-add-concurrency /></GcFormField>
    <p v-if="lane === 'apiKey'" class="gc-settings-description">{{ copy.credentialReferenceHelp }}</p>
    <p v-if="lane === 'local'" class="gc-settings-description">{{ copy.endpointHelp }}</p>

    <GcButton :disabled="busy" data-model-provider-submit @click="add">{{ copy.saveAccount }}</GcButton>
  </form>
</template>

<style scoped>
.model-provider-add { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); align-items: end; gap: var(--gc-size-16); }
.model-provider-add > label { display: grid; gap: var(--gc-size-8); color: var(--gc-tx2); }
.model-provider-add > p { grid-column: 1 / -1; }
.model-provider-add > button { justify-self: start; }
</style>
