<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { IconName } from '@/constants/shell'

defineProps<{ icon: IconName; line: string; detail?: string }>()
</script>

<template>
  <div class="flex items-start gap-gc-12 px-gc-14 py-gc-12 text-tx2">
    <GcIcon :name="icon" size="row" class="text-tx3" />
    <div>
      <p class="text-gc-13">{{ line }}</p>
      <p v-if="detail" class="mt-gc-4 text-gc-11_5 text-tx3">{{ detail }}</p>
      <slot />
    </div>
  </div>
</template>
