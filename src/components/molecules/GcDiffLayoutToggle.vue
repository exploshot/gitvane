<script setup lang="ts">
import GcTabs from '@/components/molecules/GcTabs.vue'
import { DIFF_LAYOUT_COPY, DIFF_LAYOUT_OPTIONS } from '@/constants/diffLayout'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ disabled?: boolean }>()
const settings = useSettingsStore()
</script>

<template>
  <GcTabs
    :label="DIFF_LAYOUT_COPY.label"
    :model-value="settings.diffLayout"
    :tabs="DIFF_LAYOUT_OPTIONS"
    :disabled="disabled"
    size="compact"
    @update:model-value="settings.setDiffLayout($event)"
  />
</template>
