<script setup lang="ts">
import { ref } from 'vue'

import { BUTTON_SIZES, BUTTON_VARIANTS } from '@/constants/shell'

withDefaults(defineProps<{
  variant?: keyof typeof BUTTON_VARIANTS
  size?: keyof typeof BUTTON_SIZES
  disabled?: boolean
}>(), { variant: 'secondary', size: 'default', disabled: false })

const button = ref<HTMLButtonElement | null>(null)

defineExpose({ focus: () => button.value?.focus(), getElement: () => button.value })
</script>

<template>
  <button
    ref="button"
    type="button"
    :disabled="disabled"
    :class="[BUTTON_VARIANTS[variant], BUTTON_SIZES[size]]"
    class="inline-flex shrink-0 items-center justify-center border font-semibold focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
  >
    <slot />
  </button>
</template>
