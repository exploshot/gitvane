<script setup lang="ts">
import { computed } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import { DEPENDENCY_INTEGRATION_COPY as COPY } from '@/constants/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'

const settings = useSettingsStore()
const enabled = computed(() => settings.loaded && settings.settings.dependencyInsights.onlineScanEnabled
  && !settings.settings.dependencyInsights.offlineOnly)
</script>

<template>
  <GcSettingsGroup :title="COPY.title">
    <GcSettingsRow :label="COPY.onlineToggle" :description="enabled ? COPY.onlineEnabled : COPY.onlineDisabled" control-id="dependency-online-toggle">
      <GcSettingsToggle id="dependency-online-toggle" :checked="enabled" :disabled="!settings.loaded || settings.busy" data-dependency-online-toggle @change="settings.setDependencyOnlineScan($event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
</template>
