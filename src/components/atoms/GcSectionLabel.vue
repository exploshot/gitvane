<script setup lang="ts">
import { SECTION_LABEL_CLASSES } from '@/constants/shell'

defineProps<{ label: string }>()
</script>

<template>
  <h2 :class="SECTION_LABEL_CLASSES">{{ label }}</h2>
</template>
