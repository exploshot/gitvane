import { computed, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import {
  GLOBAL_SEARCH_COMMAND_PREFIX, GLOBAL_SEARCH_COMMANDS, GLOBAL_SEARCH_COPY,
  GLOBAL_SEARCH_FIRST_INDEX, GLOBAL_SEARCH_RESULT_LIMIT,
} from '@/constants/globalSearch'
import type { GlobalSearchCommandId, GlobalSearchSectionId } from '@/constants/globalSearch'
import type { KeyboardShortcut } from '@/constants/keyboardShortcuts'
import { DENSITY_OPTIONS } from '@/constants/settings'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REBASE_MODE_SURFACE } from '@/constants/repositoryHeader'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { TabId } from '@/stores/workspace'
import type { BranchRef } from '@/types/generated/bindings'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useSettingsStore } from '@/stores/settings'
import { useStashStore } from '@/stores/stash'

export interface GlobalSearchResult {
  id: string
  label: string
  detail: string
  disabled?: boolean
  shortcut?: KeyboardShortcut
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
  const shell = useShellStore()
  const settings = useSettingsStore()
  const stash = useStashStore()
  const query = ref('')
  const activeIndex = ref(GLOBAL_SEARCH_FIRST_INDEX)
  const commandMode = computed(() => query.value.startsWith(GLOBAL_SEARCH_COMMAND_PREFIX))
  const searchQuery = computed(() => commandMode.value ? query.value.slice(GLOBAL_SEARCH_COMMAND_PREFIX.length) : query.value)

  function commandUnavailable(id: GlobalSearchCommandId): string | null {
    if (id === 'density') return settings.loaded && !settings.busy ? null : GLOBAL_SEARCH_COPY.unavailableSettings
    if (id === 'settings' || id === 'shortcuts' || id === 'home' || id === 'pullRequests' || id === 'agents') return null
    if (id === 'repository') return repoPath.value === null ? GLOBAL_SEARCH_COPY.unavailableRepository : null
    if (repoPath.value === null || repository.loadState !== 'ready' || shell.repositorySurface === REBASE_MODE_SURFACE
      || repository.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code)
      || repository.refreshState === 'error' && repository.refreshError !== null
        && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code)
      || repository.branchCheckoutPending || repository.worktreeMutationPending
      || Object.values(repository.stagingPending).some(Boolean)) return GLOBAL_SEARCH_COPY.unavailableRepository
    if (id === 'stash' && stash.stateFor(repoPath.value).savePending) return GLOBAL_SEARCH_COPY.stashSavePending
    if ((id === 'pull' || id === 'push') && (repository.branchLoadError !== null || repository.currentBranch === undefined)) {
      return GLOBAL_SEARCH_COPY.unavailableRepository
    }
    return null
  }

  function activateCommand(id: GlobalSearchCommandId): void {
    if (commandUnavailable(id) !== null) return
    if (id === 'settings') { shell.openSettings(); return }
    if (id === 'shortcuts') { shell.shortcutsModalOpen = true; return }
    if (id === 'home' || id === 'pullRequests' || id === 'agents' || id === 'repository') {
      shell.navigate({ view: id, surface: shell.repositorySurface })
      return
    }
    if (id === 'density') {
      const index = DENSITY_OPTIONS.findIndex(option => option.value === settings.density)
      if (index >= GLOBAL_SEARCH_FIRST_INDEX) {
        const next = DENSITY_OPTIONS[(index + 1) % DENSITY_OPTIONS.length]
        if (next !== undefined) void settings.setDensity(next.value)
      }
      return
    }
    if (id === 'historyPurge') {
      const path = repoPath.value
      if (path !== null) historyPurge.open(path)
      return
    }
    if (id === 'stash') { void shell.openStashSave(); return }
    void shell.requestRepositoryAction(id)
  }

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
    .filter((entry) => matches(searchQuery.value, entry.path))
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
      .filter((branch) => matches(searchQuery.value, branch.name, branch.fullName))
      .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
      .map((branch) => ({
        id: `ref:${branch.fullName}`,
        label: branch.name,
        detail: branch.fullName,
        activate: () => selectRef(branch, owner, path),
      }))
  })

  const pullRequestResults = computed<GlobalSearchResult[]>(() => inbox.rows
    .filter((row) => matches(searchQuery.value, row.pullRequest.title, String(row.pullRequest.number), row.repositoryFullPath))
    .slice(0, GLOBAL_SEARCH_RESULT_LIMIT)
    .map((row) => ({
      id: `pull-request:${row.connectionId}:${row.pullRequest.id}`,
      label: `#${row.pullRequest.number} ${row.pullRequest.title}`,
      detail: row.repositoryFullPath,
      activate: () => inbox.openRow(row),
    })))

  const commandResults = computed<GlobalSearchResult[]>(() => GLOBAL_SEARCH_COMMANDS
    .filter(command => matches(searchQuery.value, GLOBAL_SEARCH_COPY.commandActions[command.id]))
    .map(command => {
      const unavailable = commandUnavailable(command.id)
      return {
        id: `action:${command.id}`,
        label: GLOBAL_SEARCH_COPY.commandActions[command.id],
        detail: unavailable ?? GLOBAL_SEARCH_COPY.sections.actions,
        disabled: unavailable !== null,
        shortcut: command.shortcut,
        activate: () => activateCommand(command.id),
      }
    }))

  const sections = computed<GlobalSearchSection[]>(() => (commandMode.value ? [
    { id: 'actions', label: GLOBAL_SEARCH_COPY.sections.actions, results: commandResults.value },
  ] : [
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
    if (result === null || result.disabled) return false
    result.activate()
    return true
  }

  return {
    query, commandMode, activeIndex, sections, flatResults, activeResult, reset, moveActive, activateCurrent,
  }
}
