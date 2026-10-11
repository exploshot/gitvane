<script setup lang="ts">
import { computed, onMounted, reactive, watch } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { AGENT_NETWORK_OPTIONS, SANDBOX_FALLBACK_REASONS, SANDBOX_MAX_CPU, SANDBOX_MAX_MEMORY_BYTES, SANDBOX_MAX_OUTPUT_BYTES, SANDBOX_MAX_RUNTIME_SECONDS, SANDBOX_MIN_CPU, SANDBOX_MIN_MEMORY_BYTES, SANDBOX_MIN_OUTPUT_BYTES, SANDBOX_MIN_RUNTIME_SECONDS, SANDBOX_SETTINGS_COPY as copy } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'

const settings = useSettingsStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => settings.agentStatusLoading,
  subject: () => copy.backendGroup, failure: () => null })
const fields = [
  { key: 'cpuCount', label: copy.cpu, min: SANDBOX_MIN_CPU, max: SANDBOX_MAX_CPU },
  { key: 'memoryBytes', label: copy.memory, min: SANDBOX_MIN_MEMORY_BYTES, max: SANDBOX_MAX_MEMORY_BYTES },
  { key: 'runtimeSeconds', label: copy.runtime, min: SANDBOX_MIN_RUNTIME_SECONDS, max: SANDBOX_MAX_RUNTIME_SECONDS },
  { key: 'outputBytes', label: copy.output, min: SANDBOX_MIN_OUTPUT_BYTES, max: SANDBOX_MAX_OUTPUT_BYTES },
] as const
const values = reactive({
  cpuCount: String(settings.settings.sandboxing.cpuCount),
  memoryBytes: String(settings.settings.sandboxing.memoryBytes),
  runtimeSeconds: String(settings.settings.sandboxing.runtimeSeconds),
  outputBytes: String(settings.settings.sandboxing.outputBytes),
})
watch(() => settings.settings.sandboxing, value => {
  for (const field of fields) values[field.key] = String(value[field.key])
})
onMounted(() => { void settings.loadAgentStatus() })
const ready = computed(() => settings.loaded && !settings.busy)
const effective = computed(() => {
  if (settings.agentStatus?.effectiveBackend === 'microVm') return copy.microVm
  if (settings.agentStatus?.effectiveBackend === 'osSandbox') return copy.osSandbox
  return copy.unavailable
})
const fallback = computed(() => {
  const reason = settings.agentStatus?.fallbackReason
  if (reason === null || reason === undefined) return null
  return SANDBOX_FALLBACK_REASONS[String(reason)] ?? String(reason)
})
function save(key: typeof fields[number]['key']): void {
  void settings.setSandboxLimit(key, Number(values[key]))
}
</script>

<template>
  <GcSettingsGroup :title="copy.backendGroup">
    <GcSettingsRow :label="copy.backend"><span>{{ copy.microVm }}</span></GcSettingsRow>
    <GcSettingsRow :label="copy.effective" :description="settings.agentStatus?.effectiveBackend === 'osSandbox' ? copy.osSandboxHint : undefined"><span>{{ effective }}</span></GcSettingsRow>
    <GcSettingsRow v-if="fallback" :label="copy.fallback"><span>{{ fallback }}</span></GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.networkGroup">
    <GcSettingsRow :label="copy.network" :description="copy.networkHint">
      <GcSettingsSegmented :label="copy.network" :model-value="settings.settings.sandboxing.networkPolicy" :options="AGENT_NETWORK_OPTIONS" :disabled="!ready || settings.agentStatus?.effectiveBackend !== 'microVm'" @update:model-value="settings.setAgentNetworkPolicy($event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.limitsGroup">
    <GcSettingsRow v-for="field in fields" :key="field.key" :label="field.label" :description="field.key === 'runtimeSeconds' ? copy.processRuntime : undefined" :control-id="field.key">
      <GcTextInput :id="field.key" type="number" :min="field.min" :max="field.max" :model-value="values[field.key]" :disabled="!ready || (settings.agentStatus?.effectiveBackend !== 'microVm' && field.key !== 'runtimeSeconds')" @update:model-value="values[field.key] = $event" />
      <GcButton :disabled="!ready || (settings.agentStatus?.effectiveBackend !== 'microVm' && field.key !== 'runtimeSeconds')" @click="save(field.key)">{{ copy.apply }}</GcButton>
    </GcSettingsRow>
  </GcSettingsGroup>
</template>
