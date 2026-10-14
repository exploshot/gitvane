<script setup lang="ts">
import { computed, useAttrs } from 'vue'

import GcIconActionButton from '@/components/atoms/GcIconActionButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import type { IconName } from '@/constants/shell'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  label: string
  icon: IconName
  variant: 'icon' | 'explorer'
  disabled?: boolean
  tooltipText?: string
  iconOnly?: boolean
  active?: boolean
  fill?: boolean
  bordered?: boolean
}>(), { disabled: false, iconOnly: false, active: false, fill: false, bordered: false })
defineSlots<{ default?(): unknown }>()
const attrs = useAttrs()
const ownedTooltipText = computed(() => props.variant === 'explorer' ? props.label : props.tooltipText ?? props.label)
const hasTooltip = computed(() => ownedTooltipText.value.trim().length > 0)
const triggerClass = computed(() => props.variant === 'explorer'
  ? (props.iconOnly ? (props.fill ? 'h-full' : '') : (props.fill ? 'h-full w-full' : 'w-full'))
  : '')
const buttonProps = computed(() => ({ label: props.label, icon: props.icon, variant: props.variant,
  disabled: props.disabled, iconOnly: props.iconOnly, active: props.active, fill: props.fill, bordered: props.bordered }))
function buttonAttrs(): Record<string, unknown> {
  return Object.fromEntries(Object.entries(attrs).filter(([name]) => name !== 'title'))
}
</script>

<template>
  <GcTooltip v-if="hasTooltip" :text="ownedTooltipText" :trigger-class="triggerClass">
    <GcIconActionButton v-bind="{ ...buttonProps, ...buttonAttrs() }">
      <template v-if="$slots.default" #default><slot /></template>
    </GcIconActionButton>
  </GcTooltip>
  <span v-else :class="['inline-flex min-w-0', triggerClass]">
    <GcIconActionButton v-bind="{ ...buttonProps, ...buttonAttrs() }">
      <template v-if="$slots.default" #default><slot /></template>
    </GcIconActionButton>
  </span>
</template>
