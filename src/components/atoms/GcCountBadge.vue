<script setup lang="ts">
defineProps<{ count: number }>()
</script>

<template>
  <span class="flex h-gc-15 min-w-gc-15 items-center justify-center rounded-gc-8 bg-ac px-gc-3 font-mono text-gc-9 font-bold text-on-accent">
    {{ count }}
  </span>
</template>
