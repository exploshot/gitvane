<script setup lang="ts">
import GcIconAction from '@/components/atoms/GcIconAction.vue'
import type { IconName } from '@/constants/shell'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  label: string
  icon: IconName
  disabled?: boolean
  bordered?: boolean
  tooltip?: boolean
}>(), { disabled: false, bordered: false, tooltip: false })
</script>

<template>
  <GcIconAction
    v-bind="$attrs"
    variant="icon"
    :label="props.label"
    :icon="props.icon"
    :disabled="props.disabled"
    :bordered="props.bordered"
    :tooltip-text="props.tooltip ? '' : props.label"
  />
</template>
