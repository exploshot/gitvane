<script setup lang="ts">
import GcDiffLayoutToggle from '@/components/molecules/GcDiffLayoutToggle.vue'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ disabled?: boolean }>()
const settings = useSettingsStore()
</script>

<template>
  <GcDiffLayoutToggle
    :model-value="settings.diffLayout"
    :disabled="disabled"
    @update:model-value="settings.setDiffLayout($event)"
  />
</template>
