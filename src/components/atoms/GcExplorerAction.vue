<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{
  label: string
  icon: IconName
  iconOnly?: boolean
  active?: boolean
  disabled?: boolean
  fill?: boolean
}>(), { iconOnly: false, active: false, disabled: false, fill: false })
</script>

<template>
  <button
    type="button"
    :aria-label="label"
    :title="label"
    :disabled="disabled"
    :class="[iconOnly ? 'w-gc-34 justify-center px-gc-4' : 'w-full px-gc-8 text-left', active ? 'bg-branch-current text-tx' : 'text-tx2', fill ? 'h-full' : 'h-gc-29']"
    class="flex shrink-0 items-center gap-gc-6 rounded-gc-4 text-gc-12 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
  >
    <GcIcon :name="icon" size="nav" />
    <span v-if="!iconOnly" class="min-w-0 truncate">{{ label }}</span>
    <span v-if="!iconOnly && $slots.default" class="ml-auto flex shrink-0 items-center gap-gc-4 text-gc-10"><slot /></span>
  </button>
</template>
