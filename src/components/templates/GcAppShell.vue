<script setup lang="ts">
withDefaults(defineProps<{ edgeToEdge?: boolean }>(), { edgeToEdge: false })
</script>

<template>
  <div class="flex h-screen overflow-hidden bg-bg text-tx">
    <div class="w-gc-72 shrink-0"><slot name="rail" /></div>
    <div class="flex min-w-0 flex-1 flex-col">
      <div class="h-[var(--gc-shell-topbar-height)] shrink-0"><slot name="topbar" /></div>
      <main :class="edgeToEdge ? 'overflow-hidden' : 'overflow-auto px-gc-28 pb-gc-32 pt-gc-26'" class="min-h-0 flex-1"><slot /></main>
      <div class="h-[var(--gc-shell-statusbar-height)] shrink-0"><slot name="statusbar" /></div>
    </div>
  </div>
</template>
