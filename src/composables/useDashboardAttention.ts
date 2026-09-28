import { computed } from 'vue'

import { DASHBOARD_ATTENTION_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import type { IconName } from '@/constants/shell'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'

export type DashboardAction = 'conflicts' | 'changes' | 'branches'

interface AttentionItem {
  id: string
  repoPath: string
  repositoryName: string
  actionId: DashboardAction
  lastKnown: boolean
  icon: IconName
  title: string
  action: string
}

export function useDashboardAttention() {
  const dashboard = useDashboardRepositoriesStore()
  const valid = computed(() => dashboard.rows.length > 0 && dashboard.rows.every((row) => row.phase === 'ready' && row.summary !== null))
  const hasStatus = computed(() => dashboard.rows.some((row) => row.summary !== null))
  const empty = computed(() => dashboard.rows.length === 0)
  const checking = computed(() => dashboard.refreshing || dashboard.rows.some((row) => row.phase === 'loading'))
  const incomplete = computed(() => dashboard.statusIssues.length)
  const items = computed<AttentionItem[]>(() => {
    const attention: AttentionItem[] = []
    for (const row of dashboard.rows) {
      const summary = row.summary
      if (summary === null) continue
      const context = { repoPath: row.path, repositoryName: row.displayName, lastKnown: row.phase !== 'ready' || row.source === 'snapshot' }
      if (summary.conflicts > 0) {
        attention.push({ ...context, id: `${row.path}:conflicts`, actionId: 'conflicts', icon: 'warning', title: WORKSPACE_COPY.conflicts(summary.conflicts), action: WORKSPACE_COPY.resolve })
      }
      if (summary.changed > 0) {
        attention.push({ ...context, id: `${row.path}:changes`, actionId: 'changes', icon: 'file', title: WORKSPACE_COPY.changes(summary.changed), action: WORKSPACE_COPY.reviewChanges })
      }
      if (summary.detached) {
        attention.push({ ...context, id: `${row.path}:branches`, actionId: 'branches', icon: 'branch', title: WORKSPACE_COPY.detached, action: WORKSPACE_COPY.inspectBranch })
      }
    }
    return attention
  })
  const groups = computed(() => [
    { id: 'conflicts', title: DASHBOARD_ATTENTION_COPY.conflicts, items: items.value.filter((item) => item.actionId === 'conflicts') },
    { id: 'changes', title: DASHBOARD_ATTENTION_COPY.changes, items: items.value.filter((item) => item.actionId === 'changes') },
    { id: 'branches', title: DASHBOARD_ATTENTION_COPY.branches, items: items.value.filter((item) => item.actionId === 'branches') },
  ].filter((group) => group.items.length > 0))
  return { items, groups, valid, hasStatus, empty, checking, incomplete }
}
