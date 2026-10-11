<script setup lang="ts" generic="T extends string">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { onManualTablistKeydown, onTablistKeydown } from '@/composables/useTablistKeyboard'
import type { IconName } from '@/constants/shell'

interface GcTabOption<T extends string> {
  id: T
  label: string
  ariaLabel?: string
  title?: string
  icon?: IconName
  iconDataUi?: string
  count?: number | null
  countDataUi?: string
  hint?: string | null
  disabled?: boolean
  warning?: boolean
  attributes?: Record<string, string>
}

const props = withDefaults(defineProps<{
  tabs: readonly GcTabOption<T>[]
  modelValue: T
  label?: string
  size?: 'compact' | 'default' | 'large'
  appearance?: 'pill' | 'underline'
  activation?: 'automatic' | 'manual'
}>(), { size: 'default', appearance: 'pill', activation: 'automatic' })
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
const focusable = computed(() => props.tabs.find(tab => tab.id === props.modelValue && !tab.disabled)?.id
  ?? props.tabs.find(tab => !tab.disabled)?.id)
function onKeydown(event: KeyboardEvent): void {
  if (props.activation === 'manual') onManualTablistKeydown(event)
  else onTablistKeydown(event)
}
</script>

<template>
  <div class="gc-tabs" :class="[`gc-tabs--${size}`, `gc-tabs--${appearance}`]" role="tablist" :aria-label="label" @keydown="onKeydown">
    <GcButton v-for="tab in tabs" :key="tab.id" size="content" variant="ghost" role="tab"
      :aria-selected="tab.id === modelValue" :tabindex="tab.id === focusable ? 0 : -1"
      :aria-label="tab.ariaLabel" :title="tab.title" :disabled="tab.disabled"
      v-bind="tab.attributes ?? {}" :class="{ 'gc-tabs__warning': tab.warning }"
      @click="emit('update:modelValue', tab.id)">
      <GcIcon v-if="tab.icon" :name="tab.icon" size="tiny" :data-ui="tab.iconDataUi" aria-hidden="true" />
      <span>{{ tab.label }}</span>
      <span v-if="tab.count !== undefined && tab.count !== null" class="gc-tabs__count" :data-ui="tab.countDataUi">{{ tab.count }}</span>
      <span v-if="tab.hint" class="gc-tabs__hint">{{ tab.hint }}</span>
    </GcButton>
  </div>
</template>

<style scoped>
.gc-tabs { display: inline-flex; flex: none; align-items: stretch; gap: var(--gc-size-2); min-width: 0; padding: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); }
.gc-tabs :deep(button) { display: inline-flex; align-items: center; gap: var(--gc-size-4); flex: none; border: 0; border-radius: var(--gc-size-6); color: var(--gc-tx2); font-weight: 500; white-space: nowrap; }
.gc-tabs :deep(button:hover) { background: var(--gc-elev); color: var(--gc-tx); }
.gc-tabs :deep(button[aria-selected='true']) { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.gc-tabs :deep(button:focus-visible) { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.gc-tabs--compact :deep(button) { min-height: var(--gc-size-24); padding: 0 var(--gc-size-8); font-size: var(--gc-size-11); }
.gc-tabs--default :deep(button) { min-height: var(--gc-size-28); padding: 0 var(--gc-size-10); font-size: var(--gc-size-12); }
.gc-tabs--large :deep(button) { min-height: var(--gc-size-34); padding: 0 var(--gc-size-12); font-size: var(--gc-size-12_5); }
.gc-tabs--underline { border: 0; border-bottom: var(--gc-size-1) solid var(--gc-bd); border-radius: 0; background: transparent; }
.gc-tabs--underline :deep(button) { border-radius: 0; border-bottom: var(--gc-size-2) solid transparent; }
.gc-tabs--underline :deep(button[aria-selected='true']) { border-bottom-color: var(--gc-ac); background: transparent; color: var(--gc-tx); }
.gc-tabs__count { padding: 0 var(--gc-size-4); border-radius: var(--gc-size-3); background: var(--gc-elev2); color: var(--gc-tx3); font-weight: 600; }
.gc-tabs__hint { color: var(--gc-ac); font-size: var(--gc-size-10); letter-spacing: var(--gc-track-badge); }
.gc-tabs__warning { color: var(--gc-amber) !important; }
</style>
