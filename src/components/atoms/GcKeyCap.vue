<script setup lang="ts">
defineProps<{ token: string }>()
</script>

<template>
  <kbd class="inline-flex min-w-gc-20 items-center justify-center rounded-gc-4 border border-bd bg-elev px-gc-6 py-gc-2 font-mono text-gc-11 text-tx2">{{ token }}</kbd>
</template>
