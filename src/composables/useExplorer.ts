import { computed, ref } from 'vue'
import { storeToRefs } from 'pinia'

import { useRepositoryStatusGroups } from '@/composables/useRepositoryStatusGroups'
import { remoteNameOf } from '@/composables/useRefTone'
import { EXPLORER_UNCHANGED_STATUSES } from '@/constants/explorer'
import { useRepositoryStore } from '@/stores/repository'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { BranchRef, RepositoryStatus } from '@/types/generated/bindings'

export interface ExplorerRemote {
  name: string
  url: string | null
  branches: BranchRef[]
}

export interface ExplorerWorktree {
  row: WorktreeRow
  dirtyCount: number | null
  missing: boolean
}

export function explorerDirtyCount(status: RepositoryStatus): number {
  const unchanged: readonly string[] = EXPLORER_UNCHANGED_STATUSES
  return new Set(status.entries.filter((entry) => !unchanged.includes(entry.indexStatus)
    || !unchanged.includes(entry.worktreeStatus)).map((entry) => entry.path)).size
}

export function useExplorer() {
  const store = useRepositoryStore()
  const { localBranches, remoteBranches, remoteEntries, tags, worktreeRows, worktreeLoadState } = storeToRefs(store)
  const { valid, groups } = useRepositoryStatusGroups()
  const query = ref('')
  const matches = (branch: BranchRef): boolean => branch.name.toLocaleLowerCase()
    .includes(query.value.trim().toLocaleLowerCase())
  const pinned = computed(() => localBranches.value.find((branch) => branch.isHead))
  const branches = computed(() => localBranches.value.filter((branch) => !branch.isHead && matches(branch)))
  const filteredTags = computed(() => tags.value.filter(matches))
  const remotes = computed<ExplorerRemote[]>(() => {
    const groups = new Map<string, ExplorerRemote>()
    for (const branch of remoteBranches.value) {
      const name = remoteNameOf(branch)
      if (name === null) continue
      let group = groups.get(name)
      if (group === undefined) {
        const url = remoteEntries.value.find((entry) => entry.name === name)?.sanitizedUrl ?? null
        group = { name, url, branches: [] }
        groups.set(name, group)
      }
      if (matches(branch)) group.branches.push(branch)
    }
    return [...groups.values()].filter(group => group.branches.length > 0)
  })
  const workingChanges = computed(() => valid.value
    ? new Set(groups.value.flatMap((group) => group.entries.map((entry) => entry.path))).size
    : null)
  const trees = computed<ExplorerWorktree[]>(() => worktreeLoadState.value === 'ready'
    ? worktreeRows.value.map((row) => {
      const missing = row.state !== null && row.state.worktree.prunable
      return {
        row,
        missing,
        dirtyCount: missing || row.state === null ? null
          : row.state.isCurrent ? workingChanges.value : explorerDirtyCount(row.state.status),
      }
    })
    : [])
  function treesForBranch(name: string): ExplorerWorktree[] {
    return trees.value.filter(({ row }) => row.worktree.branchName === name)
  }
  return { query, pinned, branches, filteredTags, remotes, workingChanges, trees, treesForBranch }
}
