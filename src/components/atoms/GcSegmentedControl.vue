<script setup lang="ts" generic="T extends string">
import { inject, ref, useId, watch } from 'vue'
import type { Ref } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
const props = withDefaults(defineProps<{ label: string; modelValue: T; options: readonly { value: T; label: string; disabled?: boolean; dataUi?: string; dataIntegrationOption?: string; dataStackImportMembershipOption?: string; status?: 'available' | 'missing'; statusLabel?: string; hint?: string; description?: string }[]; disabled?: boolean; selectionRole?: 'group' | 'radiogroup'; layout?: 'inline' | 'equal' | 'stacked'; nativeRadio?: boolean }>(), { selectionRole: 'group', layout: 'inline', nativeRadio: false })
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
const group = ref<HTMLElement | null>(null)
const radioName = `gc-segmented-${useId()}`
watch(() => props.modelValue, value => {
  if (props.selectionRole !== 'radiogroup' || !group.value?.contains(document.activeElement)) return
  const button = [...group.value.querySelectorAll<HTMLElement>('[data-segment-value]')]
    .find(element => element.dataset.segmentValue === value)
  button?.focus()
}, { flush: 'post' })
function onKeydown(event: KeyboardEvent): void {
  if (props.selectionRole !== 'radiogroup' || props.disabled) return
  const delta = event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1
    : event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? -1 : 0
  if (delta === 0) return
  event.preventDefault()
  const available = props.options.filter(option => !option.disabled)
  const index = available.findIndex(option => option.value === props.modelValue)
  if (available.length === 0) return
  const next = available[(index + delta + available.length) % available.length]
  if (next === undefined) return
  emit('update:modelValue', next.value)
  if (props.nativeRadio) {
    const input = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[data-segment-value]')]
      .find(element => element.dataset.segmentValue === next.value)
    input?.focus()
  }
}
</script>

<template>
  <div ref="group" class="gc-segmented-control" :class="`gc-segmented-control--${layout}`" :role="selectionRole" :aria-label="label" @keydown="onKeydown">
    <span v-for="option in options" :key="option.value" :title="option.statusLabel" :data-integration-option="option.dataIntegrationOption">
      <label v-if="nativeRadio" class="gc-segmented-radio" :class="{ 'gc-segmented-radio--selected': modelValue === option.value }">
        <input type="radio" :name="radioName" :value="option.value" :checked="modelValue === option.value"
          :data-segment-value="option.value" :aria-describedby="hintId"
          :disabled="disabled || option.disabled" :data-stack-import-membership-option="option.dataStackImportMembershipOption"
          @change="emit('update:modelValue', option.value)">
        <span>{{ option.label }}<small v-if="option.description">{{ option.description }}</small></span>
      </label>
      <GcButton v-else :role="selectionRole === 'radiogroup' ? 'radio' : undefined"
        :aria-pressed="selectionRole === 'group' ? modelValue === option.value : undefined"
        :aria-checked="selectionRole === 'radiogroup' ? modelValue === option.value : undefined"
        :tabindex="selectionRole === 'radiogroup' ? (modelValue === option.value ? 0 : -1) : undefined"
        :aria-describedby="hintId" :aria-description="option.hint" :title="option.hint ?? option.statusLabel"
        :data-segment-value="option.value" :data-ui="option.dataUi"
        :data-integration-option="option.dataIntegrationOption"
        :data-stack-import-membership-option="option.dataStackImportMembershipOption"
        :disabled="disabled || option.disabled" @click="emit('update:modelValue', option.value)">
        <span v-if="option.status" class="gc-segmented-status" :data-status="option.status" aria-hidden="true" />
        {{ option.label }}
        <small v-if="option.description">{{ option.description }}</small>
      </GcButton>
      <span v-if="option.disabled && option.hint" data-integration-disabled-reason class="text-tx2">{{ option.hint }}</span>
    </span>
  </div>
</template>

<style scoped>
.gc-segmented-control { display: inline-flex; flex-shrink: 0; height: var(--gc-size-34); padding: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-9); background: var(--gc-bg); }
.gc-segmented-control button { display: inline-flex; align-items: center; gap: var(--gc-size-6); height: var(--gc-size-28); min-height: var(--gc-size-28); padding: 0 var(--gc-size-11); border-color: transparent; border-radius: var(--gc-size-7); background: transparent; font-size: calc(var(--gc-size-12) + var(--gc-ui-font-offset)); color: var(--gc-tx3); }
.gc-segmented-status { width: var(--gc-size-6); height: var(--gc-size-6); border-radius: var(--gc-round); background: var(--gc-ac); }
.gc-segmented-status[data-status='missing'] { background: var(--gc-tx3); }
.gc-segmented-control button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.gc-segmented-control button[aria-checked='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.gc-segmented-control--equal { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); height: auto; }
.gc-segmented-control--stacked { display: flex; height: auto; flex-direction: column; }
.gc-segmented-control--equal > span, .gc-segmented-control--stacked > span { min-width: 0; }
.gc-segmented-control--equal button, .gc-segmented-control--stacked button { width: 100%; height: auto; min-height: var(--gc-size-28); text-align: left; }
.gc-segmented-control small { display: block; color: var(--gc-tx3); font-size: var(--gc-size-10); }
.gc-segmented-radio { display: flex; align-items: center; gap: var(--gc-size-8); min-height: var(--gc-size-28); padding: var(--gc-size-4) var(--gc-size-8); border-radius: var(--gc-size-6); color: var(--gc-tx2); cursor: pointer; }
.gc-segmented-radio--selected { background: var(--gc-acbg); color: var(--gc-ac2); }
.gc-segmented-radio input { accent-color: var(--gc-ac); }
[data-integration-disabled-reason] { display: block; padding: 0 var(--gc-size-8); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.gc-segmented-control button:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
.gc-segmented-control button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
