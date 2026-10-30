<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { AGENT_CLI_OPTIONS, AGENT_CONCURRENCY_CONTROL_ID, AGENT_SETTINGS_COPY as copy, AGENT_SETTINGS_DEFAULT_CONCURRENCY, AGENT_SETTINGS_MAX_CONCURRENCY, AGENT_SETTINGS_MIN_CONCURRENCY, NUMERIC_SETTING_COPY, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { useSettingsStore, type ResolvedAppSettings } from '@/stores/settings'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'

const settings = useSettingsStore()
const toasts = useToastStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => settings.agentStatusLoading,
  subject: () => copy.cliGroup, failure: () => null })
onMounted(() => { void settings.loadAgentStatus() })
const cliOptions = computed(() => AGENT_CLI_OPTIONS.map(option => {
  const installed = option.value === 'codex' ? settings.agentStatus?.codexInstalled : settings.agentStatus?.claudeCodeInstalled
  const unknown = installed === null || installed === undefined
  const guest = settings.agentStatus?.effectiveBackend === 'microVm'
  const installedLabel = guest ? copy.guestInstalled : copy.installed
  const missingLabel = guest ? copy.guestMissing : copy.missing
  return { ...option, disabled: installed !== true, status: unknown ? undefined : installed ? 'available' as const : 'missing' as const,
    statusLabel: unknown ? undefined : installed ? installedLabel : missingLabel }
}))
const ready = computed(() => settings.loaded && !settings.busy)
const codexModel = ref('')
const claudeCodeModel = ref('')
watch(() => settings.settings.agents.codexModel, value => { codexModel.value = value ?? '' }, { immediate: true })
watch(() => settings.settings.agents.claudeCodeModel, value => { claudeCodeModel.value = value ?? '' }, { immediate: true })
function setCli(role: 'reviewerCli' | 'featureCli' | 'conflictCli', value: ResolvedAppSettings['agents']['reviewerCli']): void {
  void settings.setAgentCli(role, value)
}
function invalid(): void {
  toasts.show({ key: JSON.stringify([SETTINGS_TOAST_KEYS.save, 'numeric', 'maxConcurrentAgents']),
    kind: 'error', message: NUMERIC_SETTING_COPY.invalid })
}
function valid(): void {
  useMessagesStore().dismissKey(JSON.stringify([SETTINGS_TOAST_KEYS.save, 'numeric', 'maxConcurrentAgents']))
}
</script>

<template>
  <GcSettingsGroup :title="copy.cliGroup">
    <GcSettingsRow :label="copy.reviewer">
      <GcSegmentedControl :label="copy.reviewer" :model-value="settings.settings.agents.reviewerCli" :options="cliOptions" :disabled="!ready" @update:model-value="setCli('reviewerCli', $event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.feature">
      <GcSegmentedControl :label="copy.feature" :model-value="settings.settings.agents.featureCli" :options="cliOptions" :disabled="!ready" @update:model-value="setCli('featureCli', $event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.conflict">
      <GcSegmentedControl :label="copy.conflict" :model-value="settings.settings.agents.conflictCli" :options="cliOptions" :disabled="!ready" @update:model-value="setCli('conflictCli', $event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.modelGroup">
    <GcSettingsRow :label="copy.codexModel" :description="copy.modelHint">
      <GcTextInput v-model="codexModel" variant="settings" :label="copy.codexModel" :placeholder="copy.modelPlaceholder" mono :disabled="!ready" @blur="settings.setAgentModel('codexModel', codexModel)" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.claudeCodeModel" :description="copy.modelHint">
      <GcTextInput v-model="claudeCodeModel" variant="settings" :label="copy.claudeCodeModel" :placeholder="copy.modelPlaceholder" mono :disabled="!ready" @blur="settings.setAgentModel('claudeCodeModel', claudeCodeModel)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.concurrencyGroup">
    <GcNumericSetting :id="AGENT_CONCURRENCY_CONTROL_ID" :label="copy.concurrency" :description="copy.concurrencyHint"
      :value="settings.settings.agents.maxConcurrentAgents" :default-value="AGENT_SETTINGS_DEFAULT_CONCURRENCY"
      :min="AGENT_SETTINGS_MIN_CONCURRENCY" :max="AGENT_SETTINGS_MAX_CONCURRENCY" unit="count" :disabled="!ready"
      @change="settings.setMaxConcurrentAgents($event)" @invalid="invalid" @valid="valid" />
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.mcpGroup">
    <GcSettingsRow :label="copy.endpoint" :description="settings.agentStatus?.mcpEndpointEnabled ? copy.endpointAvailable : copy.endpointUnavailable">
      <span class="gc-settings-status" :data-available="settings.agentStatus?.mcpEndpointEnabled === true">
        {{ settings.agentStatus?.mcpEndpointEnabled ? settings.agentStatus.mcpEndpointAddress ?? copy.available : copy.unavailable }}
      </span>
    </GcSettingsRow>
  </GcSettingsGroup>
</template>
