<script setup lang="ts">
import { computed, onMounted } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import { AGENT_NETWORK_OPTIONS, NUMERIC_SETTING_COPY, SANDBOX_FALLBACK_REASONS, SANDBOX_DEFAULT_CPU, SANDBOX_DEFAULT_MEMORY_BYTES, SANDBOX_DEFAULT_OUTPUT_BYTES, SANDBOX_DEFAULT_RUNTIME_SECONDS, SANDBOX_MAX_CPU, SANDBOX_MAX_MEMORY_BYTES, SANDBOX_MAX_OUTPUT_BYTES, SANDBOX_MAX_RUNTIME_SECONDS, SANDBOX_MIN_CPU, SANDBOX_MIN_MEMORY_BYTES, SANDBOX_MIN_OUTPUT_BYTES, SANDBOX_MIN_RUNTIME_SECONDS, SANDBOX_SETTINGS_COPY as copy, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toasts'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcSettingsUserLayers from '@/components/organisms/GcSettingsUserLayers.vue'

const settings = useSettingsStore()
const toasts = useToastStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => settings.agentStatusLoading,
  subject: () => copy.backendGroup, failure: () => null })
const fields = [
  { key: 'cpuCount', label: copy.cpu, min: SANDBOX_MIN_CPU, max: SANDBOX_MAX_CPU, defaultValue: SANDBOX_DEFAULT_CPU, unit: 'cores' },
  { key: 'memoryBytes', label: copy.memory, min: SANDBOX_MIN_MEMORY_BYTES, max: SANDBOX_MAX_MEMORY_BYTES, defaultValue: SANDBOX_DEFAULT_MEMORY_BYTES, unit: 'bytes' },
  { key: 'runtimeSeconds', label: copy.runtime, min: SANDBOX_MIN_RUNTIME_SECONDS, max: SANDBOX_MAX_RUNTIME_SECONDS, defaultValue: SANDBOX_DEFAULT_RUNTIME_SECONDS, unit: 'seconds' },
  { key: 'outputBytes', label: copy.output, min: SANDBOX_MIN_OUTPUT_BYTES, max: SANDBOX_MAX_OUTPUT_BYTES, defaultValue: SANDBOX_DEFAULT_OUTPUT_BYTES, unit: 'bytes' },
] as const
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
const effectiveDescription = computed(() => {
  if (fallback.value) return settings.agentStatus?.effectiveBackend === 'osSandbox'
    ? copy.fallbackSummary(fallback.value) : fallback.value
  return settings.agentStatus?.effectiveBackend === 'osSandbox' ? copy.osSandboxHint : undefined
})
function invalid(): void {
  toasts.show({ key: SETTINGS_TOAST_KEYS.save, kind: 'error', message: NUMERIC_SETTING_COPY.invalid })
}
</script>

<template>
  <GcSettingsGroup :title="copy.backendGroup">
    <GcSettingsRow :label="copy.backend"><span>{{ copy.microVm }}</span></GcSettingsRow>
    <GcSettingsRow :label="copy.effective" :description="effectiveDescription">
      <GcStatusPill :tone="effective === copy.unavailable ? 'neutral' : 'success'" :label="effective" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.networkGroup">
    <GcSettingsRow :label="copy.network" :description="copy.networkHint">
      <GcSegmentedControl :label="copy.network" :model-value="settings.settings.sandboxing.networkPolicy" :options="AGENT_NETWORK_OPTIONS" :disabled="!ready || settings.agentStatus?.effectiveBackend !== 'microVm'" @update:model-value="settings.setAgentNetworkPolicy($event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.limitsGroup">
    <GcNumericSetting v-for="field in fields" :id="field.key" :key="field.key" :label="field.label"
      :description="field.key === 'runtimeSeconds' ? copy.processRuntime : undefined"
      :value="settings.settings.sandboxing[field.key]" :default-value="field.defaultValue" :min="field.min" :max="field.max"
      :unit="field.unit" :disabled="!ready || (settings.agentStatus?.effectiveBackend !== 'microVm' && field.key !== 'runtimeSeconds')"
      @change="settings.setSandboxLimit(field.key, $event)" @invalid="invalid" />
  </GcSettingsGroup>
  <GcSettingsUserLayers />
</template>
