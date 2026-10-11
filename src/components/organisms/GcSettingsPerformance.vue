<script setup lang="ts">
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import { PERFORMANCE_COPY, PERFORMANCE_FIELDS } from '@/constants/performance'
import { NUMERIC_SETTING_COPY, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toasts'

const settings = useSettingsStore()
const toasts = useToastStore()
function invalid(): void {
  toasts.show({ key: SETTINGS_TOAST_KEYS.save, kind: 'error', message: NUMERIC_SETTING_COPY.invalid })
}
</script>

<template>
  <GcSettingsGroup :title="PERFORMANCE_COPY.group">
    <GcNumericSetting v-for="field in PERFORMANCE_FIELDS" :id="field.key" :key="field.key" :label="field.label"
      :description="field.hint" :value="settings.settings.performance[field.key]" :default-value="field.defaultValue"
      :min="field.min" :max="field.max" :unit="field.unit" :disabled="settings.busy || !settings.loaded"
      @change="settings.setPerformanceValue(field.key, $event)" @invalid="invalid" />
  </GcSettingsGroup>
</template>
