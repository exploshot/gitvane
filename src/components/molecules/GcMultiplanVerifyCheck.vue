<script setup lang="ts">
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { MULTIPLAN_VERIFY_PRESENTATION } from '@/constants/multiplanPresentation'
import type { MultiplanVerifyCheck } from '@/types/generated/bindings'

defineProps<{ check: MultiplanVerifyCheck }>()
</script>

<template>
  <li class="flex flex-col gap-gc-6 border-b border-bd2 py-gc-8" :data-check-id="check.id" data-ui="multiplan.verify-check">
    <div class="flex min-w-0 flex-wrap items-center gap-gc-6">
      <span class="min-w-0 flex-1 text-gc-12 text-tx">{{ check.label }}</span>
      <GcStatusPill tone="neutral" :label="check.where" />
      <GcStatusPill v-bind="MULTIPLAN_VERIFY_PRESENTATION[check.outcome]" />
    </div>
    <span v-if="check.evidence !== null" class="break-words text-gc-11 text-tx3">{{ check.evidence }}</span>
  </li>
</template>
