<script setup lang="ts">
import { computed, onMounted } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import { AGENT_NETWORK_OPTIONS, GUEST_LAYER_COPY as layerCopy, GUEST_LAYER_ROWS, NUMERIC_SETTING_COPY, SANDBOX_FALLBACK_REASONS, SANDBOX_DEFAULT_CPU, SANDBOX_DEFAULT_MEMORY_BYTES, SANDBOX_DEFAULT_OUTPUT_BYTES, SANDBOX_DEFAULT_RUNTIME_SECONDS, SANDBOX_MAX_CPU, SANDBOX_MAX_MEMORY_BYTES, SANDBOX_MAX_OUTPUT_BYTES, SANDBOX_MAX_RUNTIME_SECONDS, SANDBOX_MIN_CPU, SANDBOX_MIN_MEMORY_BYTES, SANDBOX_MIN_OUTPUT_BYTES, SANDBOX_MIN_RUNTIME_SECONDS, SANDBOX_SETTINGS_COPY as copy, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcSettingsUserLayers from '@/components/organisms/GcSettingsUserLayers.vue'
import { useGuestLayers } from '@/composables/useGuestLayers'
import type { GuestLayerViewState } from '@/stores/guestLayers'
import type { StatusTone } from '@/constants/shell'

const settings = useSettingsStore()
const toasts = useToastStore()
const layers = useGuestLayers()
function layerTone(state: GuestLayerViewState): StatusTone {
  if (state === 'installed') return 'success'
  if (state === 'fetching') return 'accent'
  if (state === 'digestMismatch') return 'danger'
  return 'neutral'
}
function layerBytes(value: number | null | undefined): string {
  return value === null || value === undefined ? layerCopy.unknown : layerCopy.bytes(value)
}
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
function failureKey(key: typeof fields[number]['key']): string {
  return JSON.stringify([SETTINGS_TOAST_KEYS.save, 'numeric', 'sandbox', key])
}
function invalid(key: typeof fields[number]['key']): void {
  toasts.show({ key: failureKey(key), kind: 'error', message: NUMERIC_SETTING_COPY.invalid })
}
function valid(key: typeof fields[number]['key']): void {
  useMessagesStore().dismissKey(failureKey(key))
}
</script>

<template>
  <GcSettingsGroup :title="layerCopy.group">
    <GcSettingsRow v-for="row in GUEST_LAYER_ROWS" :key="row.name" :label="row.label">
      <div class="flex min-w-0 flex-wrap items-center justify-end gap-gc-6" :data-guest-layer="row.name">
        <GcStatusPill :tone="layerTone(layers.stateFor(row.name))" :label="layerCopy.state[layers.stateFor(row.name)]" />
        <span class="min-w-0 text-gc-11 text-tx2" :title="layers.layer(row.name)?.version ?? layerCopy.unknown">{{ layerCopy.version }}: {{ layers.layer(row.name)?.version ?? layerCopy.unknown }}</span>
        <span class="text-gc-11 text-tx2">{{ layerCopy.shipped }}: {{ layerBytes(layers.layer(row.name)?.shippedBytes) }}</span>
        <span class="text-gc-11 text-tx2">{{ layerCopy.installedSize }}: {{ layerBytes(layers.layer(row.name)?.installedBytes) }}</span>
        <code class="max-w-40 truncate text-gc-10 text-tx3" :title="layers.layer(row.name)?.pinnedDigest">{{ layerCopy.digest }}: {{ layers.layer(row.name)?.pinnedDigest ?? layerCopy.unknown }}</code>
        <GcButton size="sm" :data-guest-layer-fetch="row.name" :disabled="layers.pending !== null || layers.stateFor(row.name) === 'unavailable'" @click="layers.fetch(row.name)">{{ layers.stateFor(row.name) === 'installed' || layers.stateFor(row.name) === 'digestMismatch' ? layerCopy.update : layerCopy.fetch }}</GcButton>
        <GcButton size="sm" variant="dangerOutline" :data-guest-layer-remove="row.name" :disabled="layers.pending !== null || !layers.layer(row.name)?.installed && !layers.layer(row.name)?.corrupt" @click="layers.remove(row.name)">{{ layerCopy.remove }}</GcButton>
      </div>
    </GcSettingsRow>
    <div class="gc-settings-row justify-end gap-gc-6">
      <GcButton size="sm" data-guest-layer-refresh :disabled="layers.pending !== null" @click="layers.load()">{{ layerCopy.refresh }}</GcButton>
      <GcButton size="sm" data-guest-layer-prune :disabled="layers.pending !== null" @click="layers.prune()">{{ layerCopy.prune }}</GcButton>
      <GcButton size="sm" variant="dangerOutline" data-guest-layer-remove-all :disabled="layers.pending !== null" @click="layers.removeAll()">{{ layerCopy.removeAll }}</GcButton>
    </div>
  </GcSettingsGroup>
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
      @change="settings.setSandboxLimit(field.key, $event)" @invalid="invalid(field.key)" @valid="valid(field.key)" />
  </GcSettingsGroup>
  <GcSettingsUserLayers />
</template>
