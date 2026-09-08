<script setup lang="ts">
import { BUTTON_SIZES, BUTTON_VARIANTS } from '@/constants/shell'

withDefaults(defineProps<{
  variant?: keyof typeof BUTTON_VARIANTS
  size?: keyof typeof BUTTON_SIZES
  disabled?: boolean
}>(), { variant: 'secondary', size: 'default', disabled: false })
</script>

<template>
  <button
    type="button"
    :disabled="disabled"
    :class="[BUTTON_VARIANTS[variant], BUTTON_SIZES[size]]"
    class="inline-flex shrink-0 items-center justify-center border font-semibold focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed"
  >
    <slot />
  </button>
</template>
