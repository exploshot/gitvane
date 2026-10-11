<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import type { ConflictRow } from '@/composables/useConflicts'
import { CONFLICT_CASE_TONES, CONFLICT_COPY } from '@/constants/conflict'

defineProps<{ row: ConflictRow; selected: boolean; resolved: boolean }>()
const emit = defineEmits<{ select: [path: string] }>()
</script>

<template>
  <GcButton unstyled
    type="button"
    :data-path="row.conflict.path"
    :data-resolved="resolved"
    :aria-current="selected ? 'true' : undefined"
    :class="selected ? 'border-ac bg-acbg' : 'border-transparent bg-transparent'"
    data-conflict-file
    class="flex w-full items-center gap-gc-8 border-l-2 px-gc-12 py-gc-8 text-left"
    @click="emit('select', row.conflict.path)"
  >
    <GcIcon :name="resolved ? 'check' : 'file'" size="status" :class="resolved ? 'text-green' : 'text-amber'" />
    <span :title="row.conflict.path" :class="resolved ? 'text-tx3 line-through' : 'text-tx'" class="min-w-0 flex-1 truncate font-mono text-gc-12">{{ row.conflict.path }}</span>
    <GcStatusPill :tone="CONFLICT_CASE_TONES[row.kind]" :label="CONFLICT_COPY.hunkCount(row.conflict.hunks.length)" />
  </GcButton>
</template>
