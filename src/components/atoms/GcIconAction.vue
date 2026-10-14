<script setup lang="ts">
import { useAttrs } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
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
}>(), { disabled: false, tooltipText: '', iconOnly: false, active: false, fill: false, bordered: false })
defineSlots<{ default(): unknown }>()
const attrs = useAttrs()
function buttonAttrs(): Record<string, unknown> {
  return Object.fromEntries(Object.entries(attrs).filter(([name]) => name !== 'title'))
}
</script>

<template>
  <GcTooltip
    :text="variant === 'explorer' ? label : tooltipText"
    :trigger-class="variant === 'explorer' ? (iconOnly ? (fill ? 'h-full' : '') : (fill ? 'h-full w-full' : 'w-full')) : ''"
  >
    <button
      v-bind="buttonAttrs()"
      type="button"
      :aria-label="label"
      :disabled="disabled"
      :class="[
        variant === 'icon'
          ? (bordered ? 'h-gc-28 w-gc-28 border border-bd' : 'h-gc-24 w-gc-24')
          : [iconOnly ? 'w-gc-34 justify-center px-gc-4' : 'w-full px-gc-8 text-left', active ? 'bg-branch-current text-tx' : 'text-tx2', fill ? 'h-full' : 'h-gc-29'],
        variant === 'icon'
          ? 'inline-flex shrink-0 items-center justify-center rounded-gc-4 text-tx2 hover:bg-elev2 hover:text-tx focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed'
          : 'flex shrink-0 items-center gap-gc-6 rounded-gc-4 text-gc-12 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed',
      ]"
    >
      <GcIcon :name="icon" :size="variant === 'icon' ? 'branch' : 'nav'" />
      <template v-if="variant === 'explorer'">
        <span v-if="!iconOnly" class="min-w-0 truncate">{{ label }}</span>
        <span v-if="!iconOnly && $slots.default" class="ml-auto flex shrink-0 items-center gap-gc-4 text-gc-10"><slot /></span>
      </template>
    </button>
  </GcTooltip>
</template>
