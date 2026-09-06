<script setup lang="ts">
defineProps<{ title: string }>()
</script>

<template>
  <section class="gc-settings-group" :aria-label="title">
    <h3 class="gc-settings-group-title">{{ title }}</h3>
    <slot />
  </section>
</template>
