<script setup lang="ts">
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { CONFLICT_CASE_TONES, CONFLICT_COPY } from '@/constants/conflict'
import type { ConflictCase } from '@/constants/conflict'

defineProps<{ kind: ConflictCase; ancestorPresent: boolean; binary: boolean }>()
</script>

<template>
  <div :data-case="kind" data-conflict-case class="flex flex-wrap items-center gap-gc-8 border-b border-bd px-gc-12 py-gc-8">
    <GcStatusPill :tone="CONFLICT_CASE_TONES[kind]" :label="CONFLICT_COPY.cases[kind]" />
    <GcStatusPill v-if="binary" tone="draft" :label="CONFLICT_COPY.binaryPane" />
    <p class="min-w-0 text-gc-12 text-tx2">{{ CONFLICT_COPY.caseDetails[kind] }}</p>
    <p :data-ancestor="ancestorPresent" class="text-gc-11 text-tx3">{{ ancestorPresent ? CONFLICT_COPY.ancestorPresent : CONFLICT_COPY.absent.ancestor }}</p>
  </div>
</template>
