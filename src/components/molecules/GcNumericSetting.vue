<script setup lang="ts">
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { ref, watch } from 'vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import { NUMERIC_SETTING_COPY } from '@/constants/settings'
import { groupedNumericValue, numericDisplay, numericRangeHint, parseNumericSetting } from '@/utils/settingsNumbers'
import type { NumericSettingUnit } from '@/utils/settingsNumbers'

const props = defineProps<{
  id: string; label: string; description?: string; value: number; defaultValue: number;
  min: number; max: number; unit: NumericSettingUnit; disabled?: boolean
}>()
const emit = defineEmits<{ change: [value: number]; invalid: []; valid: [] }>()
const display = ref(numericDisplay(props.value, props.unit))
const draft = ref(groupedNumericValue(display.value.value))
const editing = ref(false)
watch(() => props.value, value => {
  if (editing.value) return
  display.value = numericDisplay(value, props.unit)
  draft.value = groupedNumericValue(display.value.value)
})

function focus(): void {
  draft.value = display.value.value
  editing.value = true
}

function commit(): void {
  if (!editing.value) return
  editing.value = false
  const value = parseNumericSetting(draft.value, display.value.multiplier, props.min, props.max)
  if (value === null) emit('invalid')
  else {
    emit('valid')
    if (value !== props.value) emit('change', value)
  }
  if (value !== null) display.value = numericDisplay(value, props.unit)
  draft.value = groupedNumericValue(display.value.value)
}

function reset(): void {
  editing.value = false
  display.value = numericDisplay(props.defaultValue, props.unit)
  draft.value = groupedNumericValue(display.value.value)
  emit('valid')
  emit('change', props.defaultValue)
}
</script>

<template>
  <GcSettingsRow :label="label" :description="description" :hint="numericRangeHint(min, max, defaultValue, unit)" :control-id="id">
    <div class="gc-numeric-setting">
      <div class="gc-numeric-field">
        <GcTextInput :id="id" v-model="draft" type="text" inputmode="decimal" :disabled="disabled"
          :aria-label="label" @focus="focus" @input="editing = true" @keydown.enter.prevent="commit" @blur="commit" />
        <span class="gc-numeric-suffix" aria-hidden="true">{{ display.suffix }}</span>
      </div>
      <GcIconButton v-if="value !== defaultValue" icon="undo" :label="NUMERIC_SETTING_COPY.reset" :disabled="disabled" @click="reset" />
    </div>
  </GcSettingsRow>
</template>
