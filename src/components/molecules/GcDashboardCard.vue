<script setup lang="ts">
import GcSurface from '@/components/atoms/GcSurface.vue'
</script>

<template>
  <GcSurface variant="island" class="dashboard-card"><slot /></GcSurface>
</template>

<style scoped>
.dashboard-card { display: flex; flex: 1; flex-direction: column; min-width: 0; }
</style>
