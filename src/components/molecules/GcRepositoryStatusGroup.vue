<script setup lang="ts">
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import type { StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

const props = defineProps<{
  group: RepositoryStatusGroup
  label: string
  entries: readonly StatusEntry[]
}>()

const emit = defineEmits<{ select: [path: string] }>()

function entryStatus(entry: StatusEntry): WorkingTreeStatus {
  if (props.group === 'staged') return entry.indexStatus
  if (entry.indexStatus === 'conflicted') return entry.indexStatus
  return entry.worktreeStatus
}

function entryPath(entry: StatusEntry): string {
  return entry.origPath === null ? entry.path : REPOSITORY_STATUS_COPY.renamedPath(entry.origPath, entry.path)
}
</script>

<template>
  <section :aria-label="label" :data-status-group="group" class="border-t border-bd p-gc-14">
    <div class="flex items-center justify-between gap-gc-8">
      <GcSectionLabel :label="label" />
      <span class="font-mono text-gc-11 text-tx3">{{ entries.length }}</span>
    </div>
    <p v-if="entries.length === 0" class="mt-gc-8 text-gc-11_5 text-tx3">{{ REPOSITORY_STATUS_COPY.emptyGroup }}</p>
    <ul v-else class="mt-gc-8 flex flex-col gap-gc-6">
      <li v-for="entry in entries" :key="entry.path" class="flex items-center gap-gc-8 rounded-gc-6 bg-elev px-gc-8 py-gc-6">
        <button type="button" :title="entryPath(entry)" class="min-w-0 flex-1 truncate text-left font-mono text-gc-11_5 text-tx2" @click="emit('select', entry.path)">{{ entryPath(entry) }}</button>
        <slot name="actions" :entry="entry" />
        <GcStatusPill :tone="entryStatus(entry) === 'conflicted' ? 'failed' : 'neutral'" :label="REPOSITORY_STATUS_COPY.statuses[entryStatus(entry)]" />
      </li>
    </ul>
  </section>
</template>
