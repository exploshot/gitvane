import { computed, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import {
  GLOBAL_SEARCH_COPY, GLOBAL_SEARCH_FIRST_INDEX, GLOBAL_SEARCH_RESULT_LIMIT,
} from '@/constants/globalSearch'
import type { GlobalSearchSectionId } from '@/constants/globalSearch'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { TabId } from '@/stores/workspace'
import type { BranchRef } from '@/types/generated/bindings'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { useHistoryPurgeStore } from '@/stores/historyPurge'

export interface GlobalSearchResult {
  id: string
  label: string
  detail: string
  activate: () => void
}

export interface GlobalSearchSection {
  id: GlobalSearchSectionId
  label: string
  results: GlobalSearchResult[]
}

function matches(query: string, ...values: string[]): boolean {
  const needle = query.trim().toLocaleLowerCase()
  if (needle.length === 0) return true
  return values.some((value) => value.toLocaleLowerCase().includes(needle))
}

export function useGlobalSearch() {
  const repository = useRepositoryStore()
  const { localBranches, remoteBranches, tags, repoPath } = storeToRefs(repository)
  const recent = useRecentRepositories()
  const inbox = usePullRequestInboxStore()
  const navigation = useRepositoryNavigation()
  const historyPurge = useHistoryPurgeStore()
  const query = ref('')
  const activeIndex = ref(GLOBAL_SEARCH_FIRST_INDEX)

  function selectRef(branch: BranchRef, owner: TabId | null, path: string): void {
    const target = repository.resolveTab(owner)
    if (target === null || target.state.repoPath !== path) return
    if (owner !== null && !navigation.activateTab(owner)) return
    useWorkspaceStore().commitRevealRequest = {
      tabId: owner, repoPath: path, sha: branch.targetSha, loadGeneration: repository.loadGeneration,
    }
    const shell = useShellStore()
    shell.managingWorktrees = false
    shell.navigate({ view: 'repository', surface: 'graph' })
    const loaded = repository.commitGraph.some((node) => node.sha === branch.targetSha)
      || repository.indexedCommits.some((node) => node.sha === branch.targetSha)
    if (!loaded) {
      repository.resetCommitDiff()
      repository.selectedSha = branch.targetSha
      return
    }
    if (repository.selectedSha !== branch.targetSha
      || repository.commitDiffLoadState === 'error' || repository.commitDiffLoadState === 'idle') {
      void repository.selectCommit(branch.targetSha)
    }
  }

  const repositoryResults = computed<GlobalSearchResult[]>(() => recent.displayRepositories
    .filter((entry) => matches(query.value, entry.path))
    .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
    .map((entry) => ({
      id: `repository:${entry.path}`,
      label: entry.displayName,
      detail: entry.displayPath,
      activate: () => { void navigation.openPath(entry.path) },
    })))

  const refResults = computed<GlobalSearchResult[]>(() => {
    const path = repoPath.value
    const owner = repository.activeTabId
    if (path === null) return []
    return [...localBranches.value, ...remoteBranches.value, ...tags.value]
      .filter((branch) => matches(query.value, branch.name, branch.fullName))
      .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
      .map((branch) => ({
        id: `ref:${branch.fullName}`,
        label: branch.name,
        detail: branch.fullName,
        activate: () => selectRef(branch, owner, path),
      }))
  })

  const pullRequestResults = computed<GlobalSearchResult[]>(() => inbox.rows
    .filter((row) => matches(query.value, row.pullRequest.title, String(row.pullRequest.number), row.repositoryFullPath))
    .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
    .map((row) => ({
      id: `pull-request:${row.connectionId}:${row.pullRequest.id}`,
      label: `#${row.pullRequest.number} ${row.pullRequest.title}`,
      detail: row.repositoryFullPath,
      activate: () => inbox.openRow(row),
    })))

  const sections = computed<GlobalSearchSection[]>(() => ([
    { id: 'actions', label: GLOBAL_SEARCH_COPY.sections.actions, results: repoPath.value !== null && query.value.trim().length > 0 && matches(query.value, HISTORY_PURGE_COPY.action)
      ? [{ id: 'action:history-purge', label: HISTORY_PURGE_COPY.action, detail: repoPath.value,
        activate: () => { if (repoPath.value !== null) historyPurge.open(repoPath.value) } }] : [] },
    { id: 'repositories', label: GLOBAL_SEARCH_COPY.sections.repositories, results: repositoryResults.value },
    { id: 'refs', label: GLOBAL_SEARCH_COPY.sections.refs, results: refResults.value },
    { id: 'pullRequests', label: GLOBAL_SEARCH_COPY.sections.pullRequests, results: pullRequestResults.value },
  ] satisfies GlobalSearchSection[]).filter((section) => section.results.length > 0))

  const flatResults = computed<GlobalSearchResult[]>(() => sections.value.flatMap((section) => section.results))

  const activeResult = computed<GlobalSearchResult | null>(() => {
    if (flatResults.value.length === GLOBAL_SEARCH_FIRST_INDEX) return null
    const bounded = Math.min(activeIndex.value, flatResults.value.length - 1)
    return flatResults.value[Math.max(bounded, GLOBAL_SEARCH_FIRST_INDEX)] ?? null
  })

  watch(query, () => { activeIndex.value = GLOBAL_SEARCH_FIRST_INDEX }, { flush: 'sync' })

  function reset(): void {
    query.value = ''
    activeIndex.value = GLOBAL_SEARCH_FIRST_INDEX
  }

  function moveActive(step: number): void {
    const count = flatResults.value.length
    if (count === GLOBAL_SEARCH_FIRST_INDEX) return
    const bounded = Math.min(Math.max(activeIndex.value, GLOBAL_SEARCH_FIRST_INDEX), count - 1)
    activeIndex.value = (bounded + step + count) % count
  }

  function activateCurrent(): boolean {
    const result = activeResult.value
    if (result === null) return false
    result.activate()
    return true
  }

  return {
    query, activeIndex, sections, flatResults, activeResult, reset, moveActive, activateCurrent,
  }
}
