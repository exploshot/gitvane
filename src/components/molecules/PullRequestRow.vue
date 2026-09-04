<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import type { StatusTone } from '@/constants/shell'

defineProps<{ title: string; repository: string; reference: string; detail: string; status: string; tone: StatusTone }>()
</script>

<template>
  <div class="flex items-center gap-gc-12 border-t border-bd px-gc-14 py-gc-12">
    <GcIcon name="pullRequests" size="row" :class="tone === 'draft' ? 'text-ac2' : 'text-green'" />
    <div class="min-w-0 flex-1">
      <div class="truncate text-gc-13 font-medium">{{ title }}</div>
      <div class="mt-gc-2 text-gc-11 text-tx3">{{ repository }} <span class="font-mono">{{ reference }}</span> {{ detail }}</div>
    </div>
    <GcStatusPill :tone="tone" :label="status" />
  </div>
</template>
