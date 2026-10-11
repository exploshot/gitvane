<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{ label: string; icon: IconName; disabled?: boolean; bordered?: boolean; tooltip?: boolean }>(),
  { disabled: false, bordered: false, tooltip: false })
</script>

<template>
  <button
    type="button"
    :aria-label="label"
    :title="tooltip ? undefined : label"
    :disabled="disabled"
    :class="bordered ? 'h-gc-28 w-gc-28 border border-bd' : 'h-gc-24 w-gc-24'"
    class="inline-flex shrink-0 items-center justify-center rounded-gc-4 text-tx2 hover:bg-elev2 hover:text-tx focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
  >
    <GcIcon :name="icon" size="branch" />
  </button>
</template>
