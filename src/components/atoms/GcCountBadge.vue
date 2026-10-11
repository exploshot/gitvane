<script setup lang="ts">
import { COUNT_BADGE_CLASSES } from '@/constants/shell'

withDefaults(defineProps<{ count: number | string; tone?: 'muted' | 'accent' }>(), { tone: 'muted' })
</script>

<template>
  <span data-count-badge :class="COUNT_BADGE_CLASSES[tone]">{{ count }}</span>
</template>
