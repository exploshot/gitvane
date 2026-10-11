<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { AGENT_CLI_OPTIONS, AGENT_CONCURRENCY_CONTROL_ID, AGENT_SETTINGS_COPY as copy, AGENT_SETTINGS_MAX_CONCURRENCY, AGENT_SETTINGS_MIN_CONCURRENCY } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { AppSettings } from '@/types/generated/bindings'

const settings = useSettingsStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => settings.agentStatusLoading,
  subject: () => copy.cliGroup, failure: () => null })
const concurrency = ref(String(settings.settings.agents.maxConcurrentAgents))
watch(() => settings.settings.agents.maxConcurrentAgents, value => { concurrency.value = String(value) })
onMounted(() => { void settings.loadAgentStatus() })
const cliOptions = computed(() => AGENT_CLI_OPTIONS.map(option => ({
  ...option,
  label: `${option.label} · ${option.value === 'codex'
    ? settings.agentStatus?.codexInstalled ? copy.installed : copy.missing
    : settings.agentStatus?.claudeCodeInstalled ? copy.installed : copy.missing}`,
})))
const ready = computed(() => settings.loaded && !settings.busy)
function setCli(role: 'reviewerCli' | 'featureCli' | 'conflictCli', value: AppSettings['agents']['reviewerCli']): void {
  void settings.setAgentCli(role, value)
}
function saveConcurrency(): void {
  void settings.setMaxConcurrentAgents(Number(concurrency.value))
}
</script>

<template>
  <GcSettingsGroup :title="copy.cliGroup">
    <GcSettingsRow :label="copy.reviewer">
      <GcSettingsSegmented :label="copy.reviewer" :model-value="settings.settings.agents.reviewerCli" :options="cliOptions" :disabled="!ready" @update:model-value="setCli('reviewerCli', $event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.feature">
      <GcSettingsSegmented :label="copy.feature" :model-value="settings.settings.agents.featureCli" :options="cliOptions" :disabled="!ready" @update:model-value="setCli('featureCli', $event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.conflict">
      <GcSettingsSegmented :label="copy.conflict" :model-value="settings.settings.agents.conflictCli" :options="cliOptions" :disabled="!ready" @update:model-value="setCli('conflictCli', $event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.concurrencyGroup">
    <GcSettingsRow :label="copy.concurrency" :description="copy.concurrencyHint" :control-id="AGENT_CONCURRENCY_CONTROL_ID">
      <GcTextInput :id="AGENT_CONCURRENCY_CONTROL_ID" type="number" :min="AGENT_SETTINGS_MIN_CONCURRENCY" :max="AGENT_SETTINGS_MAX_CONCURRENCY" :model-value="concurrency" :disabled="!ready" @update:model-value="concurrency = $event" />
      <GcButton :disabled="!ready" @click="saveConcurrency">{{ copy.apply }}</GcButton>
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.mcpGroup">
    <GcSettingsRow :label="copy.endpointState" :description="copy.endpointUnavailable"><span>{{ copy.unavailable }}</span></GcSettingsRow>
    <GcSettingsRow :label="copy.endpoint"><span>{{ settings.agentStatus?.mcpEndpointAddress ?? copy.unavailable }}</span></GcSettingsRow>
  </GcSettingsGroup>
</template>
