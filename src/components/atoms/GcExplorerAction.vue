<script setup lang="ts">
import GcIconAction from '@/components/atoms/GcIconAction.vue'
import type { IconName } from '@/constants/shell'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  label: string
  icon: IconName
  iconOnly?: boolean
  active?: boolean
  disabled?: boolean
  fill?: boolean
}>(), { iconOnly: false, active: false, disabled: false, fill: false })
</script>

<template>
  <GcIconAction
    v-bind="$attrs"
    variant="explorer"
    :label="props.label"
    :icon="props.icon"
    :disabled="props.disabled"
    :icon-only="props.iconOnly"
    :active="props.active"
    :fill="props.fill"
  >
    <template v-if="$slots.default" #default><slot /></template>
  </GcIconAction>
</template>
