<script setup lang="ts">
import { ref } from 'vue'
const element = ref<HTMLButtonElement | null>(null)
defineExpose({ element })
</script>

<template>
  <button ref="element" type="button"><slot /></button>
</template>
