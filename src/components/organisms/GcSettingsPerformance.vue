<script setup lang="ts">
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import { PERFORMANCE_COPY, PERFORMANCE_FIELDS } from '@/constants/performance'
import { NUMERIC_SETTING_COPY, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'

const settings = useSettingsStore()
const toasts = useToastStore()
function failureKey(key: typeof PERFORMANCE_FIELDS[number]['key']): string {
  return JSON.stringify([SETTINGS_TOAST_KEYS.save, 'numeric', 'performance', key])
}
function invalid(key: typeof PERFORMANCE_FIELDS[number]['key']): void {
  toasts.show({ key: failureKey(key), kind: 'error', message: NUMERIC_SETTING_COPY.invalid })
}
function valid(key: typeof PERFORMANCE_FIELDS[number]['key']): void {
  useMessagesStore().dismissKey(failureKey(key))
}
</script>

<template>
  <GcSettingsGroup :title="PERFORMANCE_COPY.group">
    <GcNumericSetting v-for="field in PERFORMANCE_FIELDS" :id="field.key" :key="field.key" :label="field.label"
      :description="field.hint" :value="settings.settings.performance[field.key]" :default-value="field.defaultValue"
      :min="field.min" :max="field.max" :unit="field.unit" :disabled="settings.busy || !settings.loaded"
      @change="settings.setPerformanceValue(field.key, $event)" @invalid="invalid(field.key)" @valid="valid(field.key)" />
  </GcSettingsGroup>
</template>
