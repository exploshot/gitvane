<script setup lang="ts">
withDefaults(defineProps<{ lines?: number; mono?: boolean }>(), { lines: 3, mono: false })
</script>

<template>
  <div class="gc-skeleton" :data-gc-skeleton-mono="mono" aria-hidden="true">
    <span v-for="line in lines" :key="line" class="gc-skeleton-line" />
  </div>
</template>

<style scoped>
.gc-skeleton { display: grid; gap: var(--gc-size-8); width: 100%; }
.gc-skeleton-line {
  display: block;
  height: var(--gc-size-12);
  border-radius: var(--gc-size-5);
  background: linear-gradient(90deg, var(--gc-elev) 0%, var(--gc-elev2) 50%, var(--gc-elev) 100%);
  background-size: 200% 100%;
  animation: gc-skeleton-sweep 1.4s ease-in-out infinite;
}
.gc-skeleton[data-gc-skeleton-mono='true'] .gc-skeleton-line { height: var(--gc-size-10); border-radius: var(--gc-size-3); }
.gc-skeleton-line:nth-child(3n) { width: 62%; }
.gc-skeleton-line:nth-child(3n + 2) { width: 84%; }
@keyframes gc-skeleton-sweep {
  from { background-position: 200% 0; }
  to { background-position: -200% 0; }
}
@media (prefers-reduced-motion: reduce) {
  .gc-skeleton-line { animation: none; background: var(--gc-elev2); }
}
</style>
