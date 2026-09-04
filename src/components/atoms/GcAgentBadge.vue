<script setup lang="ts">
import { AGENT_TONES, IDENTITY_SIZES } from '@/constants/shell'
import type { AgentTone } from '@/constants/shell'

withDefaults(defineProps<{
  initials: string
  label: string
  tone: AgentTone
  size?: keyof typeof IDENTITY_SIZES
}>(), { size: 'small' })
</script>

<template>
  <span :aria-label="label" role="img" :class="[AGENT_TONES[tone], IDENTITY_SIZES[size]]" class="flex shrink-0 items-center justify-center font-bold text-on-accent">
    {{ initials }}
  </span>
</template>
