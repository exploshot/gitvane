<script setup lang="ts">
defineProps<{ label: string; description?: string; hint?: string; controlId?: string; disabled?: boolean }>()
</script>

<template>
  <div class="gc-settings-row" :aria-disabled="disabled || undefined">
    <div>
      <label v-if="controlId" :for="controlId" class="gc-settings-label">{{ label }}</label>
      <h4 v-else class="gc-settings-label">{{ label }}</h4>
      <p v-if="description" class="gc-settings-description">{{ description }}</p>
      <p v-if="hint" class="gc-settings-range-hint">{{ hint }}</p>
    </div>
    <slot />
  </div>
</template>
