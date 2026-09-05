import { computed } from 'vue'

import { useRepositoryStatusGroups } from '@/composables/useRepositoryStatusGroups'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import type { IconName } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'

export type DashboardAction = 'conflicts' | 'changes' | 'branches'

interface AttentionItem {
  id: DashboardAction
  icon: IconName
  title: string
  action: string
}

export function useDashboardAttention() {
  const repository = useRepositoryStore()
  const { valid, groups } = useRepositoryStatusGroups()
  const items = computed<AttentionItem[]>(() => {
    if (repository.loadState !== 'ready' || repository.stagingError !== null || !valid.value || repository.status === null) return []
    const attention: AttentionItem[] = []
    const conflicts = repository.status.entries.filter((entry) =>
      entry.indexStatus === 'conflicted' || entry.worktreeStatus === 'conflicted')
    if (conflicts.length > 0) {
      attention.push({ id: 'conflicts', icon: 'warning', title: WORKSPACE_COPY.conflicts(conflicts.length), action: WORKSPACE_COPY.resolve })
    }
    const changedPaths = new Set(groups.value.flatMap((group) => group.entries
      .filter((entry) => entry.indexStatus !== 'conflicted' && entry.worktreeStatus !== 'conflicted')
      .map((entry) => entry.path)))
    if (changedPaths.size > 0) {
      attention.push({ id: 'changes', icon: 'file', title: WORKSPACE_COPY.changes(changedPaths.size), action: WORKSPACE_COPY.reviewChanges })
    }
    if (repository.status.detached) {
      attention.push({ id: 'branches', icon: 'branch', title: WORKSPACE_COPY.detached, action: WORKSPACE_COPY.inspectBranch })
    }
    return attention
  })
  return { items, valid }
}
