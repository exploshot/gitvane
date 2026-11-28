import { computed } from 'vue'
import type { ComputedRef } from 'vue'

import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS, isConflictedEntry } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { belongsToGroup, useStatusEntries } from '@/composables/useRepositoryStatusGroups'
import type { StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

export interface WorkingTreeRow {
  key: string
  group: RepositoryStatusGroup
  entry: StatusEntry
  status: WorkingTreeStatus
  label: string
}

function rowStatus(entry: StatusEntry, group: RepositoryStatusGroup): WorkingTreeStatus {
  if (group === 'staged') return entry.indexStatus
  if (isConflictedEntry(entry)) return 'conflicted'
  return entry.worktreeStatus
}

function rowLabel(entry: StatusEntry): string {
  return entry.origPath === null
    ? entry.path
    : REPOSITORY_STATUS_COPY.renamedPath(entry.origPath, entry.path)
}

export function workingTreeRowKey(group: RepositoryStatusGroup, path: string): string {
  return `${group}:${path}`
}

export function workingTreeRows(entries: readonly StatusEntry[]): readonly WorkingTreeRow[] {
  return REPOSITORY_STATUS_GROUPS.flatMap((group) => entries
    .filter((entry) => belongsToGroup(entry, group))
    .map((entry) => ({
      key: workingTreeRowKey(group, entry.path),
      group,
      entry,
      status: rowStatus(entry, group),
      label: rowLabel(entry),
    })))
}

export function useWorkingTreeRows(): {
  valid: ComputedRef<boolean>
  clean: ComputedRef<boolean>
  rows: ComputedRef<readonly WorkingTreeRow[]>
} {
  const { valid, entries } = useStatusEntries()
  const rows = computed(() => workingTreeRows(entries.value))
  const clean = computed(() => valid.value && rows.value.length === 0)
  return { valid, clean, rows }
}
