<script setup lang="ts">
import { BUTTON_VARIANTS } from '@/constants/shell'

withDefaults(defineProps<{
  variant?: keyof typeof BUTTON_VARIANTS
  disabled?: boolean
}>(), { variant: 'secondary', disabled: false })
</script>

<template>
  <button
    type="button"
    :disabled="disabled"
    :class="BUTTON_VARIANTS[variant]"
    class="inline-flex h-gc-34 shrink-0 items-center justify-center gap-gc-7 rounded-gc-8 border px-gc-15 text-gc-13 font-semibold focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed"
  >
    <slot />
  </button>
</template>
