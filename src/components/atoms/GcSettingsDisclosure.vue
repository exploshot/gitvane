<script setup lang="ts">
defineProps<{ label: string; open?: boolean }>()
</script>

<template>
  <details class="gc-settings-description" :open="open">
    <summary class="cursor-pointer">{{ label }}</summary>
    <slot />
  </details>
</template>
