import { computed } from 'vue'
import { storeToRefs } from 'pinia'

import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { useRepositoryStore } from '@/stores/repository'
import type { StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

function isWorkingTreeStatus(value: unknown): value is WorkingTreeStatus {
  return typeof value === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, value)
}

function isStatusEntry(value: unknown): value is StatusEntry {
  if (typeof value !== 'object' || value === null) return false
  return 'path' in value && typeof value.path === 'string'
    && 'origPath' in value && (value.origPath === null || typeof value.origPath === 'string')
    && 'indexStatus' in value && isWorkingTreeStatus(value.indexStatus)
    && 'worktreeStatus' in value && isWorkingTreeStatus(value.worktreeStatus)
}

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

export function useRepositoryStatusGroups() {
  const { status } = storeToRefs(useRepositoryStore())
  const valid = computed(() => status.value !== null
    && Array.isArray(status.value.entries) && status.value.entries.every(isStatusEntry))
  const groups = computed(() => REPOSITORY_STATUS_GROUPS.map((id) => ({
    id,
    label: REPOSITORY_STATUS_COPY.groups[id],
    entries: valid.value && status.value !== null
      ? status.value.entries.filter((entry) => belongsToGroup(entry, id))
      : [],
  })))
  const clean = computed(() => valid.value && groups.value.every((group) => group.entries.length === 0))
  return { valid, groups, clean }
}
