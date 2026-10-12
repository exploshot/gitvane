<script setup lang="ts">
import { ref } from 'vue'

const element = ref<HTMLElement | null>(null)
defineExpose({ element })
</script>

<template>
  <section ref="element" class="canvas-host"><slot name="edges" /><slot name="nodes" /><slot name="overlays" /><slot /></section>
</template>

<style scoped>
.canvas-host { position: relative; min-width: 0; min-height: 0; overflow: clip; contain: paint; isolation: isolate; background-color: var(--gc-panel); background-image: radial-gradient(var(--gc-bd) var(--gc-size-1), transparent var(--gc-size-1)); background-size: var(--gc-size-16) var(--gc-size-16); }
</style>
