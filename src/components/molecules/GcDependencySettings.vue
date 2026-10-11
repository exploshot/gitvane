<script setup lang="ts">
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import { DEPENDENCY_INTEGRATION_COPY as COPY } from '@/constants/dependencyInsights'

defineProps<{ enabled: boolean; disabled: boolean }>()
const emit = defineEmits<{ change: [enabled: boolean] }>()
</script>

<template>
  <GcSettingsGroup :title="COPY.title">
    <GcSettingsRow :label="COPY.onlineToggle" :description="enabled ? COPY.onlineEnabled : COPY.onlineDisabled" control-id="dependency-online-toggle">
      <GcSettingsToggle id="dependency-online-toggle" :checked="enabled" :disabled="disabled" data-dependency-online-toggle @change="emit('change', $event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
</template>
