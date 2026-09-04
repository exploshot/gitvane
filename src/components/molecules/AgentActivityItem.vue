<script setup lang="ts">
import GcAgentBadge from '@/components/atoms/GcAgentBadge.vue'
import type { AgentTone } from '@/constants/shell'

defineProps<{ name: string; initials: string; tone: AgentTone; activity: string; time: string }>()
</script>

<template>
  <div class="flex items-start gap-gc-10 py-gc-12">
    <GcAgentBadge :initials="initials" :label="name" :tone="tone" />
    <div class="text-gc-12 leading-gc-body">
      <strong>{{ name }}</strong> {{ activity }}
      <div class="mt-gc-2 text-gc-10_5 text-tx3">{{ time }}</div>
    </div>
  </div>
</template>
