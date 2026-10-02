<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{ label: string; icon: IconName; disabled?: boolean }>(), { disabled: false })
</script>

<template>
  <button
    type="button"
    :aria-label="label"
    :title="label"
    :disabled="disabled"
    class="inline-flex h-gc-24 w-gc-24 shrink-0 items-center justify-center rounded-gc-4 text-tx2 hover:bg-elev2 hover:text-tx focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
  >
    <GcIcon :name="icon" size="branch" />
  </button>
</template>
