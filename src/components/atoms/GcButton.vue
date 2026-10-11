<script setup lang="ts">
import { ref } from 'vue'

import { BUTTON_SIZES, BUTTON_VARIANTS } from '@/constants/shell'

withDefaults(defineProps<{
  variant?: keyof typeof BUTTON_VARIANTS
  size?: keyof typeof BUTTON_SIZES
  align?: 'center' | 'start'
  disabled?: boolean
  type?: 'button' | 'submit' | 'reset'
  unstyled?: boolean
}>(), { variant: 'secondary', size: 'default', align: 'center', disabled: false, type: 'button', unstyled: false })

const button = ref<HTMLButtonElement | null>(null)

defineExpose({
  focus: () => button.value?.focus(),
  scrollIntoView: (options?: Parameters<HTMLButtonElement['scrollIntoView']>[0]) => button.value?.scrollIntoView?.(options),
  element: button,
  getElement: () => button.value,
})
</script>

<template>
  <button
    ref="button"
    :type="type"
    :disabled="disabled"
    :class="unstyled ? '' : [disabled && variant === 'danger' ? BUTTON_VARIANTS.secondary : BUTTON_VARIANTS[variant], BUTTON_SIZES[size], align === 'start' ? 'justify-start' : 'justify-center', 'inline-flex shrink-0 items-center border']"
    class="focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
  >
    <slot />
  </button>
</template>
