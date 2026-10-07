import { computed } from 'vue'

import { assembleExplorerTree, matchesExplorerQuery, refTreeRows, remoteTreeRows } from '@/composables/explorerTree'
import type { ExplorerExpansion, ExplorerMessage, ExplorerNoteAction, ExplorerNoteTone, ExplorerTreeRow, ExplorerTreeSection } from '@/composables/explorerTree'
import type { ExplorerRemote, ExplorerWorktree } from '@/composables/useExplorer'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import type { PartialWorktreeRemoval } from '@/composables/useWorktreeActions'
import { REPOSITORY_COPY } from '@/constants/copy'
import { EXPLORER_COPY } from '@/constants/explorer'
import { STASH_COPY } from '@/constants/stash'
import { SUBMODULE_COPY, SUBMODULE_ISSUE_LABELS, SUBMODULE_TRUNCATION_LABELS } from '@/constants/submodules'
import { WORKTREE_COPY } from '@/constants/worktrees'
import type { RemoteHostSpecsState } from '@/stores/remoteConnections'
import type { RepositoryLoadState } from '@/stores/repository'
import type { StashLoadState } from '@/stores/stash'
import type { BranchRef, IpcError, StashEntry, SubmoduleEntry, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry } from '@/types/generated/bindings'

export interface ExplorerRemoteHost {
  daemonVersion: string
  siblings: readonly { endpoint: string; label: string }[]
  specs: RemoteHostSpecsState
}

export interface ExplorerTreeSources {
  query: () => string
  expansion: () => ExplorerExpansion
  repoPath: () => string | null
  repositoryUnavailable: () => boolean
  remoteHost: () => ExplorerRemoteHost | null
  branches: () => readonly BranchRef[]
  branchesLoaded: () => boolean
  branchLoadError: () => IpcError | null
  remotes: () => readonly ExplorerRemote[]
  remoteEntriesLoaded: () => boolean
  remoteEntriesError: () => IpcError | null
  fetchError: () => string | null
  tags: () => readonly BranchRef[]
  filteredTags: () => readonly BranchRef[]
  stashes: () => readonly StashEntry[]
  stashState: () => StashLoadState
  stashError: () => IpcError | null
  stashActionError: () => IpcError | null
  trees: () => readonly ExplorerWorktree[]
  worktreeLoadState: () => RepositoryLoadState
  worktreeError: () => IpcError | null
  worktreeOpenFailure: () => string | null
  worktreeActionError: () => IpcError | null
  worktreePartialRemoval: () => PartialWorktreeRemoval | null
  worktreeNotice: () => string | null
  submodules: () => readonly SubmoduleEntry[]
  submoduleState: () => SubmoduleLoadState
  submoduleError: () => IpcError | null
  submoduleIssues: () => readonly SubmoduleIssue[]
  submoduleTruncation: () => SubmoduleTruncation | null
  subtrees: () => readonly SubtreeEntry[]
  subtreeComplete: () => boolean
  subtreeState: () => SubmoduleLoadState
  subtreeError: () => IpcError | null
  subtreeActionError: () => IpcError | null
}

interface MessageExtra { detail?: string | null; action?: ExplorerNoteAction | null }

function note(parentKey: string, id: string, tone: ExplorerNoteTone, text: string, extra: { ui?: string } = {}): ExplorerTreeRow {
  return { kind: 'note', key: `${parentKey}/note:${id}`, parentKey, depth: 0, tone, text, ui: extra.ui ?? null }
}

function message(ui: string, tone: ExplorerNoteTone, text: string, extra: MessageExtra = {}): ExplorerMessage {
  return { key: ui, tone, text, detail: extra.detail ?? null, ui, action: extra.action ?? null }
}

const hasEntries = (count: number | null): boolean => count !== null && count > 0

export function useExplorerTreeRows(sources: ExplorerTreeSources) {
  const hasQuery = computed(() => sources.query().trim().length > 0)
  const matches = (...values: readonly (string | null)[]): boolean => matchesExplorerQuery(sources.query(), ...values)
  const stashes = computed(() => sources.stashes().filter(entry => matches(entry.message, entry.branchName)))
  const trees = computed(() => sources.trees().filter(tree => matches(tree.row.worktree.branchName, tree.row.worktree.path)))
  const submodules = computed(() => sources.submodules().filter(entry => matches(entry.path)))
  const subtrees = computed(() => sources.subtrees().filter(entry => matches(entry.prefix)))
  const noMatchesOr = (empty: string): string => hasQuery.value ? EXPLORER_COPY.noMatches : empty

  function remoteHostSection(): ExplorerTreeSection[] {
    const host = sources.remoteHost()
    if (host === null) return []
    const repositories = host.siblings.length + 1
    const specsUi = { ui: 'explorer-remote-host-specs' }
    return [{
      id: 'remote-host', count: repositories, defaultExpanded: true,
      body: key => [
        note(key, 'daemon', 'muted', EXPLORER_COPY.daemonVersion(host.daemonVersion), { ui: 'explorer-remote-host-daemon' }),
        note(key, 'repositories', 'muted', EXPLORER_COPY.activeRepositories(repositories), { ui: 'explorer-remote-host-repositories' }),
        host.specs.status === 'loaded' ? note(key, 'specs', 'muted', EXPLORER_COPY.hostSpecsSummary(host.specs.specs), specsUi)
          : host.specs.status === 'loading' ? note(key, 'specs', 'status', EXPLORER_COPY.hostSpecsLoading, specsUi)
            : host.specs.status === 'failed' ? note(key, 'specs', 'failure', EXPLORER_COPY.hostSpecsFailed(host.specs.message), specsUi)
              : note(key, 'specs', 'muted', EXPLORER_COPY.hostSpecsUnknown, specsUi),
        ...host.siblings.map((sibling): ExplorerTreeRow => ({
          kind: 'host-sibling', key: `${key}/sibling:${sibling.endpoint}`, parentKey: key, depth: 0, endpoint: sibling.endpoint, label: sibling.label,
        })),
      ],
    }]
  }

  function localSection(): ExplorerTreeSection {
    const error = sources.branchLoadError()
    const unavailable = sources.repositoryUnavailable() || error !== null
    const loading = sources.repoPath() !== null && !unavailable && !sources.branchesLoaded()
    const count = unavailable || loading ? null : sources.branches().length
    return {
      id: 'local', count, defaultExpanded: unavailable || count !== 0,
      alwaysVisible: key => unavailable ? [note(key, 'error', 'muted', EXPLORER_COPY.repositoryUnavailable)] : [],
      body: key => {
        if (unavailable) return []
        if (loading) return [note(key, 'loading', 'status', EXPLORER_COPY.branchesLoading)]
        const rows = refTreeRows(sources.branches(), { scope: 'local', parentKey: key, depth: 0, strip: '', expansion: sources.expansion(), forceExpanded: hasQuery.value })
        return rows.length > 0 ? rows : [note(key, 'empty', 'muted', noMatchesOr(REPOSITORY_COPY.noBranches))]
      },
    }
  }

  function remotesSection(): ExplorerTreeSection {
    const metadataError = sources.remoteEntriesError()
    const open = sources.repoPath() !== null
    const unavailable = sources.repositoryUnavailable() || sources.branchLoadError() !== null
    const ready = sources.branchesLoaded() && sources.remoteEntriesLoaded()
    const loading = open && !unavailable && !ready && metadataError === null
    const count = !open ? 0 : unavailable || !sources.branchesLoaded() ? null : sources.remotes().reduce((total, remote) => total + remote.branches.length, 0)
    return {
      id: 'remotes', count, defaultExpanded: unavailable || metadataError !== null || count !== 0,
      body: key => {
        if (loading) return [note(key, 'loading', 'status', EXPLORER_COPY.remotesLoading)]
        if (unavailable) return [note(key, 'error', 'muted', EXPLORER_COPY.repositoryUnavailable)]
        if (metadataError !== null && !sources.branchesLoaded()) return [note(key, 'error', 'muted', EXPLORER_COPY.repositoryUnavailable)]
        if (open && !ready && metadataError === null) return []
        const tree = remoteTreeRows(sources.remotes(), key, sources.expansion(), hasQuery.value)
        if (metadataError !== null) return [note(key, 'error', 'muted', EXPLORER_COPY.remoteMetadataError), ...tree]
        return tree.length > 0 ? tree : [note(key, 'empty', 'muted', noMatchesOr(REPOSITORY_COPY.noRemotes))]
      },
    }
  }

  function tagsSection(): ExplorerTreeSection {
    const open = sources.repoPath() !== null
    const failed = open && (sources.repositoryUnavailable() || sources.branchLoadError() !== null)
    const loading = open && !sources.branchesLoaded() && !failed
    const count = loading || failed ? null : sources.filteredTags().length
    return {
      id: 'tags', count, defaultExpanded: loading || hasEntries(count),
      body: key => {
        if (failed) return [note(key, 'error', 'muted', REPOSITORY_COPY.branchErrorHeading)]
        if (loading) return [note(key, 'loading', 'status', EXPLORER_COPY.branchesLoading)]
        const rows = refTreeRows(sources.filteredTags(), { scope: 'tags', parentKey: key, depth: 0, strip: '', expansion: sources.expansion(), forceExpanded: hasQuery.value })
        return rows.length > 0 ? rows : [note(key, 'empty', 'muted', sources.tags().length === 0 ? REPOSITORY_COPY.noTags : EXPLORER_COPY.noMatches)]
      },
    }
  }

  function stashesSection(): ExplorerTreeSection {
    const state = sources.stashState()
    const count = state === 'ready' ? stashes.value.length : null
    return {
      id: 'stashes', count, defaultExpanded: state === 'loading' || hasEntries(count),
      body: key => {
        if (state === 'loading') return [note(key, 'loading', 'status', STASH_COPY.loading)]
        if (state !== 'ready') return []
        if (stashes.value.length > 0) return stashes.value.map((entry): ExplorerTreeRow => ({ kind: 'stash', key: `stash:${entry.index}:${entry.oid}`, parentKey: key, depth: 0, entry }))
        return [note(key, 'empty', 'muted', sources.stashes().length === 0 ? STASH_COPY.empty : EXPLORER_COPY.noMatches, { ui: 'explorer-stashes.empty' })]
      },
    }
  }

  function worktreeRows(key: string, tree: ExplorerWorktree): ExplorerTreeRow[] {
    const row: ExplorerTreeRow = { kind: 'worktree', key: `worktree:${tree.row.worktree.path}`, parentKey: key, depth: 0, tree }
    return tree.row.error === null ? [row] : [row, note(key, `worktree-error:${tree.row.worktree.path}`, 'failure', tree.row.error.message)]
  }

  function worktreesSection(): ExplorerTreeSection {
    const state = sources.worktreeLoadState()
    const unavailable = sources.repositoryUnavailable()
    const count = unavailable ? null : state === 'ready' ? trees.value.length : sources.repoPath() === null ? 0 : null
    return {
      id: 'worktrees', count, defaultExpanded: unavailable || state === 'loading' || hasEntries(count),
      body: key => {
        if (unavailable) return [note(key, 'error', 'muted', EXPLORER_COPY.repositoryUnavailable)]
        if (state === 'loading') return [note(key, 'loading', 'status', WORKTREE_COPY.loading)]
        if (state === 'error') return []
        if (trees.value.length > 0) return trees.value.flatMap(tree => worktreeRows(key, tree))
        return [note(key, 'empty', 'muted', sources.trees().length === 0 ? REPOSITORY_COPY.noWorktrees : EXPLORER_COPY.noMatches)]
      },
    }
  }

  function submodulesSection(): ExplorerTreeSection {
    const state = sources.submoduleState()
    const issues = sources.submoduleIssues()
    const count = state === 'ready' ? submodules.value.length : null
    return {
      id: 'submodules', count, defaultExpanded: state === 'loading' || issues.length > 0 || hasEntries(count),
      body: key => {
        if (sources.repoPath() === null || state === 'idle') return [note(key, 'idle', 'muted', SUBMODULE_COPY.idle, { ui: 'explorer-submodules-idle' })]
        if (state === 'loading') return [note(key, 'loading', 'status', SUBMODULE_COPY.loading)]
        if (sources.submoduleError() !== null) return []
        const rows: ExplorerTreeRow[] = []
        if (sources.submodules().length === 0 && issues.length === 0) rows.push(note(key, 'empty', 'muted', SUBMODULE_COPY.empty, { ui: 'explorer-submodules-empty' }))
        else if (submodules.value.length === 0 && issues.length === 0) rows.push(note(key, 'empty', 'muted', EXPLORER_COPY.noMatches))
        if (issues.length > 0) {
          rows.push(note(key, 'issues', 'muted', SUBMODULE_COPY.repositoryIssues, { ui: 'explorer-submodules-issues' }))
          rows.push(...issues.map(issue => note(key, `issue:${issue.path ?? ''}:${issue.reason}`, 'status',
            issue.path === null ? SUBMODULE_ISSUE_LABELS[issue.reason] : SUBMODULE_COPY.issueAt(issue.path, SUBMODULE_ISSUE_LABELS[issue.reason]),
            { ui: 'explorer-submodules-issue' })))
        }
        rows.push(...submodules.value.map((entry): ExplorerTreeRow => ({ kind: 'submodule', key: `submodule:${entry.path}`, parentKey: key, depth: 0, entry })))
        const truncation = sources.submoduleTruncation()
        if (truncation !== null) rows.push(note(key, 'truncated', 'status', SUBMODULE_TRUNCATION_LABELS[truncation], { ui: 'explorer-submodules-truncated' }))
        return rows
      },
    }
  }

  function subtreesSection(): ExplorerTreeSection {
    const state = sources.subtreeState()
    const count = state === 'ready' ? subtrees.value.length : null
    return {
      id: 'subtrees', count, defaultExpanded: state === 'loading' || hasEntries(count) || (state === 'ready' && !sources.subtreeComplete()),
      body: key => {
        if (state === 'loading') return [note(key, 'loading', 'status', SUBMODULE_COPY.subtreesLoading)]
        if (state !== 'ready') return []
        if (subtrees.value.length > 0) {
          const rows = subtrees.value.map((entry): ExplorerTreeRow => ({ kind: 'subtree', key: `subtree:${entry.prefix}`, parentKey: key, depth: 0, entry }))
          if (!sources.subtreeComplete()) rows.push(note(key, 'incomplete', 'status', SUBMODULE_COPY.subtreesIncomplete, { ui: 'explorer-subtrees.incomplete' }))
          return rows
        }
        if (!sources.subtreeComplete()) return [note(key, 'incomplete', 'status', SUBMODULE_COPY.subtreesIncomplete, { ui: 'explorer-subtrees.incomplete' })]
        return [note(key, 'empty', 'muted', noMatchesOr(SUBMODULE_COPY.subtreesSidebarEmpty), { ui: 'explorer-subtrees.empty' })]
      },
    }
  }

  const rows = computed(() => assembleExplorerTree([
    ...remoteHostSection(), localSection(), remotesSection(), tagsSection(),
    stashesSection(), worktreesSection(), submodulesSection(), subtreesSection(),
  ], sources.expansion()))

  const messages = computed<ExplorerMessage[]>(() => {
    const branchError = sources.branchLoadError()
    const metadataError = sources.remoteEntriesError()
    const fetchError = sources.fetchError()
    const stashError = sources.stashState() === 'error' ? sources.stashError() : null
    const stashActionError = sources.stashActionError()
    const listError = sources.worktreeError()
    const openFailure = sources.worktreeOpenFailure()
    const actionError = sources.worktreeActionError()
    const partial = sources.worktreePartialRemoval()
    const notice = sources.worktreeNotice()
    const submoduleError = sources.submoduleState() === 'loading' ? null : sources.submoduleError()
    const subtreeError = sources.subtreeState() === 'error' ? sources.subtreeError() : null
    const subtreeActionError = sources.subtreeActionError()
    return [
      ...(branchError === null ? [] : [message('explorer-branches-error', 'alert', REPOSITORY_COPY.branchErrorHeading,
        { detail: branchError.message, action: sources.repoPath() === null ? null : 'retry-branches' })]),
      ...(metadataError === null ? [] : [message('explorer-remotes-error', 'alert', EXPLORER_COPY.remoteMetadataError, { detail: metadataError.message, action: 'retry-remotes' })]),
      ...(fetchError === null ? [] : [message('explorer-fetch-error', 'alert', fetchError)]),
      ...(stashError === null ? [] : [message('explorer-stashes.error', 'alert', stashError.message)]),
      ...(stashActionError === null ? [] : [message('explorer-stashes.action-error', 'alert', stashActionError.message)]),
      ...(listError === null || sources.worktreeLoadState() === 'loading' ? [] : [message('explorer-worktrees.error', 'alert', listError.message)]),
      ...(openFailure === null ? [] : [message('explorer-worktree-open-error', 'alert', openFailure)]),
      ...(actionError === null ? [] : [message('explorer-worktree-action.error', 'alert', actionError.message, { detail: actionError.code })]),
      ...(partial === null ? [] : [message('explorer-worktree-action.partial', 'warning', WORKTREE_COPY.branchSurvives(partial.worktreePath, partial.branchName),
        { detail: partial.message, action: 'dismiss-worktree-outcome' })]),
      ...(notice === null ? [] : [message('explorer-worktree-action.notice', 'status', notice)]),
      ...(submoduleError === null || sources.repoPath() === null ? [] : [message('explorer-submodules-error', 'alert', submoduleError.message)]),
      ...(subtreeError === null ? [] : [message('explorer-subtrees.error', 'alert', subtreeError.message)]),
      ...(subtreeActionError === null ? [] : [message('explorer-subtrees.action-error', 'alert', subtreeActionError.message)]),
    ]
  })

  return { rows, messages }
}
