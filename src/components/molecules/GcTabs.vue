<script setup lang="ts" generic="T extends string | number">
import { computed, inject } from 'vue'
import type { Ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import { onManualTablistKeydown, onTablistKeydown } from '@/composables/useTablistKeyboard'
import type { IconName } from '@/constants/shell'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'

interface GcTabContent {
  label: string
  ariaLabel?: string
  title?: string
  icon?: IconName
  iconDataUi?: string
  count?: number | string | null
  countDataUi?: string
  hint?: string | null
  showHint?: boolean
  disabled?: boolean
  warning?: boolean
  status?: 'available' | 'missing'
  statusLabel?: string
  description?: string
  dataUi?: string
  dataIntegrationOption?: string
  dataStackImportMembershipOption?: string
  attributes?: Record<string, string>
}
type GcTabOption<T extends string | number> = GcTabContent & ({ id: T; value?: never } | { value: T; id?: never })

const props = withDefaults(defineProps<{
  tabs: readonly GcTabOption<T>[]
  modelValue: T | null
  label?: string
  size?: 'compact' | 'default' | 'large'
  variant?: 'segmented' | 'underline'
  appearance?: 'underline'
  layout?: 'inline' | 'equal' | 'stacked'
  disabled?: boolean
  activation?: 'automatic' | 'manual'
}>(), { size: 'default', variant: 'segmented', layout: 'inline', activation: 'automatic' })
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
function tabId(tab: GcTabOption<T>): T {
  if (tab.id !== undefined) return tab.id
  if (tab.value !== undefined) return tab.value
  throw new Error('Tab has no id or value')
}
const focusable = computed(() => {
  const available = props.tabs.filter(tab => !props.disabled && !tab.disabled)
  const selected = available.find(tab => tabId(tab) === props.modelValue)
  const first = available[0]
  return selected ? tabId(selected) : first ? tabId(first) : undefined
})
function onKeydown(event: KeyboardEvent): void {
  if (props.activation === 'manual') onManualTablistKeydown(event)
  else onTablistKeydown(event)
}
</script>

<template>
  <div class="gc-tabs" :class="[`gc-tabs--${size}`, `gc-tabs--${appearance ?? variant}`, `gc-tabs--${layout}`]" :style="layout === 'equal' ? { gridTemplateColumns: `repeat(${tabs.length}, minmax(0, 1fr))` } : undefined" role="tablist" :aria-label="label" @keydown="onKeydown">
    <GcButton v-for="tab in tabs" :key="tabId(tab)" size="content" variant="ghost" role="tab"
      :aria-selected="tabId(tab) === modelValue" :tabindex="tabId(tab) === focusable ? 0 : -1"
      :aria-label="tab.ariaLabel" :aria-describedby="hintId" :aria-description="tab.hint" :title="tab.title ?? tab.statusLabel ?? tab.hint" :disabled="disabled || tab.disabled"
      :data-ui="tab.dataUi" :data-integration-option="tab.dataIntegrationOption"
      :data-stack-import-membership-option="tab.dataStackImportMembershipOption"
      v-bind="tab.attributes ?? {}" :class="['gc-tabs__button', { 'gc-tabs__warning': tab.warning }]"
      @click="emit('update:modelValue', tabId(tab))">
      <GcIcon v-if="tab.icon" :name="tab.icon" size="tiny" :data-ui="tab.iconDataUi" aria-hidden="true" />
      <span v-if="tab.status" class="gc-tabs__status" :data-status="tab.status" aria-hidden="true" />
      <span>{{ tab.label }}<small v-if="tab.description">{{ tab.description }}</small></span>
      <GcCountBadge v-if="tab.count !== undefined && tab.count !== null" :count="tab.count" :data-ui="tab.countDataUi" />
      <span v-if="tab.hint && tab.showHint" class="gc-tabs__hint">{{ tab.hint }}</span>
    </GcButton>
  </div>
</template>

<style scoped>
.gc-tabs { display: inline-flex; flex: none; align-items: stretch; gap: var(--gc-size-2); min-width: 0; padding: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); }
.gc-tabs .gc-tabs__button { display: inline-flex; align-items: center; gap: var(--gc-size-4); flex: none; border: 0; border-radius: var(--gc-size-6); color: var(--gc-tx2); font-weight: 500; white-space: nowrap; }
.gc-tabs .gc-tabs__button:hover { color: var(--gc-tx); }
.gc-tabs .gc-tabs__button[aria-selected='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.gc-tabs .gc-tabs__button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.gc-tabs--compact .gc-tabs__button { min-height: var(--gc-size-24); padding: 0 var(--gc-size-8); font-size: var(--gc-size-11); }
.gc-tabs--default .gc-tabs__button { min-height: var(--gc-size-28); padding: 0 var(--gc-size-10); font-size: var(--gc-size-12); }
.gc-tabs--large .gc-tabs__button { min-height: var(--gc-size-34); padding: 0 var(--gc-size-12); font-size: var(--gc-size-12_5); }
.gc-tabs--underline { border: 0; border-bottom: var(--gc-size-1) solid var(--gc-bd); border-radius: 0; background: transparent; }
.gc-tabs--underline .gc-tabs__button { border-radius: 0; border-bottom: var(--gc-size-2) solid transparent; }
.gc-tabs--underline .gc-tabs__button[aria-selected='true'] { border-bottom-color: var(--gc-ac); background: transparent; color: var(--gc-tx); }
.gc-tabs--equal { display: grid; grid-template-columns: repeat(auto-fit, minmax(0, 1fr)); }
.gc-tabs--equal .gc-tabs__button, .gc-tabs--stacked .gc-tabs__button { width: 100%; text-align: left; }
.gc-tabs--stacked { display: flex; flex-direction: column; align-items: stretch; }
.gc-tabs__status { width: var(--gc-size-6); height: var(--gc-size-6); border-radius: var(--gc-round); background: var(--gc-ac); }
.gc-tabs__status[data-status='missing'] { background: var(--gc-tx3); }
.gc-tabs small { display: block; color: var(--gc-tx3); font-size: var(--gc-size-10); }
.gc-tabs__hint { color: var(--gc-ac); font-size: var(--gc-size-10); letter-spacing: var(--gc-track-badge); }
.gc-tabs__warning { color: var(--gc-amber) !important; }
</style>
