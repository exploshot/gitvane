import { computed } from 'vue'
import type { ComputedRef } from 'vue'
import { storeToRefs } from 'pinia'

import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS, isConflictedEntry } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { useRepositoryStore } from '@/stores/repository'
import type { StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

interface RepositoryStatusGroupView {
  id: RepositoryStatusGroup
  label: string
  entries: readonly StatusEntry[]
}

function isWorkingTreeStatus(value: unknown): value is WorkingTreeStatus {
  return typeof value === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, value)
}

export function isStatusEntry(value: unknown): value is StatusEntry {
  if (typeof value !== 'object' || value === null) return false
  return 'path' in value && typeof value.path === 'string'
    && 'origPath' in value && (value.origPath === null || typeof value.origPath === 'string')
    && 'indexStatus' in value && isWorkingTreeStatus(value.indexStatus)
    && 'worktreeStatus' in value && isWorkingTreeStatus(value.worktreeStatus)
}

function isTrackedChange(status: WorkingTreeStatus): boolean {
  return status !== 'unmodified' && status !== 'ignored' && status !== 'untracked'
}

export function belongsToGroup(entry: StatusEntry, group: RepositoryStatusGroup): boolean {
  switch (group) {
    case 'staged':
      return isTrackedChange(entry.indexStatus) && !isConflictedEntry(entry)
    case 'unstaged':
      return isTrackedChange(entry.worktreeStatus) || isConflictedEntry(entry)
    case 'untracked':
      return entry.worktreeStatus === 'untracked'
  }
}

function repositoryStatusGroups(entries: readonly StatusEntry[]): readonly RepositoryStatusGroupView[] {
  return REPOSITORY_STATUS_GROUPS.map((id) => ({
    id,
    label: REPOSITORY_STATUS_COPY.groups[id],
    entries: entries.filter((entry) => belongsToGroup(entry, id)),
  }))
}

export function useStatusEntries(): {
  valid: ComputedRef<boolean>
  entries: ComputedRef<readonly StatusEntry[]>
} {
  const { status } = storeToRefs(useRepositoryStore())
  const valid = computed(() => status.value !== null
    && Array.isArray(status.value.entries) && status.value.entries.every(isStatusEntry))
  const entries = computed<readonly StatusEntry[]>(() => (
    valid.value && status.value !== null ? status.value.entries : []
  ))
  return { valid, entries }
}

export function useRepositoryStatusGroups() {
  const { valid, entries } = useStatusEntries()
  const groups = computed(() => repositoryStatusGroups(entries.value))
  const clean = computed(() => valid.value && groups.value.every((group) => group.entries.length === 0))
  return { valid, groups, clean }
}
