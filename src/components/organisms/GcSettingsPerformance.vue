<script setup lang="ts">
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcPerformanceSetting from '@/components/molecules/GcPerformanceSetting.vue'
import { PERFORMANCE_COPY, PERFORMANCE_FIELDS } from '@/constants/performance'
import { useSettingsStore } from '@/stores/settings'

const settings = useSettingsStore()
</script>

<template>
  <GcSettingsGroup :title="PERFORMANCE_COPY.group">
    <GcPerformanceSetting v-for="field in PERFORMANCE_FIELDS" :key="field.key" :field="field"
      :value="settings.settings.performance[field.key]" :disabled="settings.busy || !settings.loaded"
      @change="(key, value) => settings.setPerformanceValue(key, value)" @reset="settings.resetPerformanceValue($event)" />
  </GcSettingsGroup>
</template>
