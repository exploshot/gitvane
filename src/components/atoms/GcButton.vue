<script setup lang="ts">
import { ref } from 'vue'

import { BUTTON_SIZES, BUTTON_VARIANTS } from '@/constants/shell'

withDefaults(defineProps<{
  variant?: keyof typeof BUTTON_VARIANTS
  size?: keyof typeof BUTTON_SIZES
  disabled?: boolean
  type?: 'button' | 'submit' | 'reset'
}>(), { variant: 'secondary', size: 'default', disabled: false, type: 'button' })

const button = ref<HTMLButtonElement | null>(null)

defineExpose({ focus: () => button.value?.focus() })
</script>

<template>
  <button
    ref="button"
    :type="type"
    :disabled="disabled"
    :class="[BUTTON_VARIANTS[variant], BUTTON_SIZES[size]]"
    class="inline-flex shrink-0 items-center justify-center border font-semibold focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
  >
    <slot />
  </button>
</template>
