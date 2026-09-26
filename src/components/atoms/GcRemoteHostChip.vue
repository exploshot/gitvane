<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'

defineProps<{ host: string }>()
</script>

<template>
  <span
    data-ui="remote-host-chip"
    class="inline-flex h-gc-19 min-w-0 flex-1 items-center gap-gc-5 rounded-gc-5 border border-bd bg-elev2 px-gc-7 text-gc-11 font-semibold leading-none text-tx2"
  >
    <GcIcon name="remote" size="chip" />
    <span class="min-w-0 truncate">{{ host }}</span>
  </span>
</template>
