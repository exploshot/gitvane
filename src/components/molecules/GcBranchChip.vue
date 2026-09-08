<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'

defineProps<{ name: string }>()
</script>

<template>
  <span class="inline-flex min-w-0 items-center gap-gc-5 font-mono text-gc-11_5 text-teal">
    <GcIcon name="branch" size="branch" />
    <span class="truncate" :title="name">{{ name }}</span>
  </span>
</template>
