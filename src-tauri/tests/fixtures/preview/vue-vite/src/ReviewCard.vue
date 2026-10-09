<script setup lang="ts">
defineProps<{ label: string }>()
</script>

<template>
  <article>{{ label }}</article>
  <Teleport to="#portal"><span>{{ label }} portal</span></Teleport>
</template>
