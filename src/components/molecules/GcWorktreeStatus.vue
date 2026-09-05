<script setup lang="ts">
import { computed } from 'vue'

import GcRepositoryStatusGroup from '@/components/molecules/GcRepositoryStatusGroup.vue'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import type { RepositoryStatus, StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

const props = defineProps<{ status: RepositoryStatus }>()

function isTrackedChange(status: WorkingTreeStatus): boolean {
  return status !== 'unmodified' && status !== 'ignored' && status !== 'untracked'
}

function belongsToGroup(entry: StatusEntry, group: RepositoryStatusGroup): boolean {
  switch (group) {
    case 'staged':
      return isTrackedChange(entry.indexStatus) && entry.indexStatus !== 'conflicted'
    case 'unstaged':
      return isTrackedChange(entry.worktreeStatus) || entry.indexStatus === 'conflicted'
    case 'untracked':
      return entry.worktreeStatus === 'untracked'
  }
}

const groups = computed(() => REPOSITORY_STATUS_GROUPS.map((id) => ({
  id,
  label: REPOSITORY_STATUS_COPY.groups[id],
  entries: props.status.entries.filter((entry) => belongsToGroup(entry, id)),
})))
</script>

<template>
  <div>
    <GcRepositoryStatusGroup
      v-for="group in groups"
      :key="group.id"
      :group="group.id"
      :label="group.label"
      :entries="group.entries"
    />
  </div>
</template>
