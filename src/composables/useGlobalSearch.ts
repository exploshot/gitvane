import { computed, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import { repositoryPathSegment } from '@/composables/useRepositoryPath'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import {
  GLOBAL_SEARCH_COPY, GLOBAL_SEARCH_FIRST_INDEX, GLOBAL_SEARCH_RESULT_LIMIT,
} from '@/constants/globalSearch'
import type { GlobalSearchSectionId } from '@/constants/globalSearch'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { TabId } from '@/stores/workspace'
import type { BranchRef, ProviderChangeRequest } from '@/types/generated/bindings'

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
  const providers = useProvidersStore()
  const navigation = useRepositoryNavigation()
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

  function openPullRequest(request: ProviderChangeRequest): void {
    const changeRepository = providers.repository
    if (changeRepository === null) return
    const shell = useShellStore()
    useWorkspaceStore().openReviewTab({
      connectionId: changeRepository.connectionId,
      remoteId: changeRepository.remoteId,
      fullPath: changeRepository.fullPath,
      number: request.number,
    }, `#${request.number} ${request.title}`)
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
  }

  const repositoryResults = computed<GlobalSearchResult[]>(() => recent.repositories
    .filter((entry) => matches(query.value, entry.path))
    .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
    .map((entry) => ({
      id: `repository:${entry.path}`,
      label: repositoryPathSegment(entry.path) ?? entry.path,
      detail: entry.path,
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

  const pullRequestResults = computed<GlobalSearchResult[]>(() => providers.requests
    .filter((request) => matches(query.value, request.title, String(request.number), request.sourceBranch))
    .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
    .map((request) => ({
      id: `pull-request:${request.id}`,
      label: `#${request.number} ${request.title}`,
      detail: `${request.sourceBranch} → ${request.targetBranch}`,
      activate: () => openPullRequest(request),
    })))

  const sections = computed<GlobalSearchSection[]>(() => ([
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

  watch(query, () => { activeIndex.value = GLOBAL_SEARCH_FIRST_INDEX })

  function reset(): void {
    query.value = ''
    activeIndex.value = GLOBAL_SEARCH_FIRST_INDEX
  }

  function moveActive(step: number): void {
    const count = flatResults.value.length
    if (count === GLOBAL_SEARCH_FIRST_INDEX) return
    activeIndex.value = (activeIndex.value + step + count) % count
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
