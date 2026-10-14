<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import type { ConflictRow } from '@/composables/useConflicts'
import { CONFLICT_CASE_TONES, CONFLICT_COPY } from '@/constants/conflict'

defineProps<{ row: ConflictRow; selected: boolean; resolved: boolean }>()
const emit = defineEmits<{ select: [path: string] }>()
</script>

<template>
  <GcListRow :full-title="row.conflict.path"
    :data-path="row.conflict.path"
    :data-resolved="resolved"
    :selected="selected"
    density="compact"
    data-conflict-file
    @click="emit('select', row.conflict.path)"
  >
    <template #leading><GcIcon :name="resolved ? 'check' : 'file'" size="status" :class="resolved ? 'text-green' : 'text-amber'" /></template>
    <template #title><span :class="resolved ? 'text-tx3 line-through' : 'text-tx'" class="font-mono text-gc-12">{{ row.conflict.path }}</span></template>
    <template #meta><GcStatusPill :tone="CONFLICT_CASE_TONES[row.kind]" :label="CONFLICT_COPY.hunkCount(row.conflict.hunks.length)" /></template>
  </GcListRow>
</template>
