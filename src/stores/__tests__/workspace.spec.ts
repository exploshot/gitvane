import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import { repositoryTabLabel } from '@/composables/useRepositoryPath'
import { EXPLORER_EXPANSION_MAX_KEYS, EXPLORER_EXPANSION_MAX_KEY_BYTES, EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES } from '@/constants/explorer'
import { WORKSPACE_TAB_COPY } from '@/constants/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { CommitDraftInput, RepositoryTabViewRecord, WorktreeInspectionViewRecord } from '@/stores/workspace'

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const THIRD_REPO = '/Volumes/repos/store'
const ABSENT_TAB = 'tab-absent'
const WORKSPACE_TAB_POPULATION_FLOOR = 1

beforeEach(() => { setActivePinia(createPinia()) })

describe('useWorkspaceStore', () => {
  it('opens one local review tab per repository and local pull request identity', () => {
    const store = useWorkspaceStore()
    const identity = { repoPath: FIRST_REPO, localPullRequestId: 'local-review-1' }
    const first = store.openLocalReviewTab(identity, 'Local review')
    const reopened = store.openLocalReviewTab(identity, 'Renamed label')

    expect(store.tabs.length).toBeGreaterThanOrEqual(WORKSPACE_TAB_POPULATION_FLOOR)
    expect(reopened).toBe(first)
    expect(store.activeTab).toMatchObject({
      kind: 'review',
      reviewSource: 'local',
      repoPath: FIRST_REPO,
      localReview: identity,
    })
  })

  it('keeps explorer offsets per tab and removes closed-tab positions', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    expect(store.rememberExplorerScroll(first, 671)).toBe(true)
    expect(store.rememberExplorerScroll(second, 125)).toBe(true)
    store.activateTab(first)
    expect(store.explorerScrollFor(first)).toBe(671)
    expect(store.explorerScrollFor(second)).toBe(125)
    store.closeTab(first)
    expect(store.explorerScrolls[first]).toBeUndefined()
    expect(store.rememberExplorerScroll(first, 200)).toBe(false)
    expect(store.explorerScrollFor(second)).toBe(125)
    const reopened = store.openRepositoryTab(FIRST_REPO)
    expect(reopened).not.toBe(first)
    expect(store.explorerScrollFor(reopened)).toBe(0)
    expect(store.rememberExplorerScroll(reopened, Number.NaN)).toBe(false)
    expect(store.rememberExplorerScroll(reopened, -1)).toBe(false)
  })

  it('keeps explorer section expansion per tab for the session and drops it with the tab', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    expect(store.setExplorerExpansion(first, 'section:tags', true)).toBe(true)
    expect(store.setExplorerExpansion(first, 'local:folder:codex/', false)).toBe(true)
    expect(store.explorerExpansionFor(first)).toEqual({ 'section:tags': true, 'local:folder:codex/': false })
    expect(store.explorerExpansionFor(second)).toEqual({})
    store.closeTab(first)
    expect(store.explorerExpansions[first]).toBeUndefined()
    expect(store.setExplorerExpansion(first, 'section:tags', true)).toBe(false)
    expect(store.setExplorerExpansion(ABSENT_TAB, 'section:tags', true)).toBe(false)
    expect(store.setExplorerExpansion(second, '', true)).toBe(false)
    expect(store.setExplorerExpansion(second, 'x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES + 1), true)).toBe(false)
    expect(store.setExplorerExpansion(second, '__proto__', false)).toBe(true)
    expect(Object.prototype.hasOwnProperty.call(store.explorerExpansionFor(second), '__proto__')).toBe(true)
    const bounded = Object.fromEntries(Array.from({ length: EXPLORER_EXPANSION_MAX_KEYS }, (_, index) => [`ref:${index}`, true]))
    expect(store.restoreExplorerExpansions(second, bounded)).toBe(true)
    expect(Object.keys(store.explorerExpansionFor(second)).length).toBeLessThanOrEqual(EXPLORER_EXPANSION_MAX_KEYS)
    expect(new TextEncoder().encode(JSON.stringify(store.explorerExpansionFor(second))).length)
      .toBeLessThanOrEqual(EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES)
    expect(store.setExplorerExpansion(second, 'ref:overflow', true)).toBe(true)
  })

  it('retains a newly collapsed ref when older expanded refs fill the byte budget', () => {
    const store = useWorkspaceStore()
    const tab = store.openRepositoryTab(FIRST_REPO)
    const prefix = 'remote:origin:'
    const key = (index: number) => `${prefix}${index}:${'x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES - prefix.length - String(index).length - 1)}`
    const existing = Object.fromEntries(Array.from({ length: 31 }, (_, index) => [key(index), true]))
    expect(store.restoreExplorerExpansions(tab, existing)).toBe(true)
    const before = Object.keys(store.explorerExpansionFor(tab))
    expect(before.length).toBeGreaterThan(1)
    const collapsedKey = key(31)
    expect(store.setExplorerExpansion(tab, collapsedKey, false)).toBe(true)
    expect(store.explorerExpansionFor(tab)[collapsedKey]).toBe(false)
    expect(store.explorerExpansionFor(tab)[before[0]!]).toBeUndefined()
  })

  it('opens one tab per repository path and activates an existing tab instead of duplicating it', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    store.openRepositoryTab(THIRD_REPO)

    const reopened = store.openRepositoryTab(FIRST_REPO)

    const identities = store.tabs.map((tab) => `${tab.kind}:${tab.repoPath}`)
    expect(identities.length).toBeGreaterThan(1)
    expect(new Set(identities).size).toBe(identities.length)
    expect(store.tabCount).toBe(3)
    expect(reopened).toBe(first)
    expect(store.activeTabId).toBe(first)
    expect(second).not.toBe(first)
  })

  it('keys a repository tab by its canonical path so a trailing or doubled separator reuses the tab', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)

    expect(store.openRepositoryTab(`${FIRST_REPO}/`)).toBe(first)
    expect(store.openRepositoryTab(`${FIRST_REPO}///`)).toBe(first)
    expect(store.openRepositoryTab('/Volumes//repos/next-git-gui')).toBe(first)
    expect(store.tabCount).toBe(1)
    expect(store.tabFor(first)?.repoPath).toBe(FIRST_REPO)
    expect(store.repositoryTabFor(`${FIRST_REPO}/`)?.id).toBe(first)
  })

  it('keeps a case difference distinct because a canonical path never folds case', () => {
    const store = useWorkspaceStore()
    const lower = store.openRepositoryTab('/Volumes/repos/casing')
    const upper = store.openRepositoryTab('/Volumes/repos/Casing')

    expect(store.tabCount).toBe(2)
    expect(upper).not.toBe(lower)
  })

  it('carries a plain serializable record with a label and an availability flag', () => {
    const store = useWorkspaceStore()
    const id = store.openRepositoryTab(FIRST_REPO)
    const tab = store.tabFor(id)

    expect(tab).not.toBeNull()
    expect(tab?.label).toBe('next-git-gui')
    expect(tab?.available).toBe(true)
    expect(store.tabs.length).toBeGreaterThan(0)
    expect(JSON.parse(JSON.stringify(store.tabs))).toEqual(store.tabs)

    expect(store.setTabAvailability(id, false)).toBe(true)
    expect(store.tabFor(id)?.available).toBe(false)
    expect(store.setTabAvailability(ABSENT_TAB, true)).toBe(false)
  })

  it('falls back to the unnamed label when a path carries no segment', () => {
    expect(repositoryTabLabel('/')).toBe(WORKSPACE_TAB_COPY.unnamedRepository)
  })

  it('activates only a registered tab', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)

    expect(store.activeTabId).toBe(second)
    expect(store.activateTab(ABSENT_TAB)).toBe(false)
    expect(store.activeTabId).toBe(second)
    expect(store.activateTab(first)).toBe(true)
    expect(store.activeTabId).toBe(first)
    expect(store.activeTab?.repoPath).toBe(FIRST_REPO)
  })

  it('leaves both active-tab pointers on the live slice when an unknown id is activated', () => {
    const store = useWorkspaceStore()
    const repository = useRepositoryStore()
    store.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    const second = store.openRepositoryTab(SECOND_REPO)
    repository.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })

    expect(Object.keys(repository.tabStates).length).toBeGreaterThan(0)
    expect(store.activateTab(ABSENT_TAB)).toBe(false)
    expect(repository.activateTab(ABSENT_TAB)).toBe(false)
    expect(store.activeTabId).toBe(second)
    expect(repository.activeTabId).toBe(second)
    expect(repository.repoPath).toBe(SECOND_REPO)
    expect(repository.loadState).toBe('ready')
  })

  it('reclaims every per-tab repository entry when a tab is closed through the workspace store', () => {
    const store = useWorkspaceStore()
    const repository = useRepositoryStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    const second = store.openRepositoryTab(SECOND_REPO)
    repository.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })

    expect(Object.keys(repository.tabStates)).toEqual([first])
    expect(Object.keys(repository.tabHandles)).toEqual([first])

    expect(store.closeTab(first)).toBe(second)
    expect(Object.keys(repository.tabStates)).toHaveLength(0)
    expect(Object.keys(repository.tabHandles)).toHaveLength(0)
    expect(repository.activeTabId).toBe(second)
    expect(repository.repoPath).toBe(SECOND_REPO)

    expect(store.closeTab(second)).toBeNull()
    expect(Object.keys(repository.tabStates)).toHaveLength(0)
    expect(Object.keys(repository.tabHandles)).toHaveLength(0)
    expect(repository.activeTabId).toBeNull()
    expect(repository.repoPath).toBeNull()
  })

  it('activates the right neighbour when the active tab is closed', () => {
    const store = useWorkspaceStore()
    const repository = useRepositoryStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    const third = store.openRepositoryTab(THIRD_REPO)
    store.activateTab(second)

    expect(store.tabCount).toBe(3)
    expect(store.closeTab(second)).toBe(third)
    expect(store.activeTabId).toBe(third)
    expect(repository.activeTabId).toBe(third)
    expect(store.tabs.map((tab) => tab.id)).toEqual([first, third])
  })

  it('activates the left neighbour when the last tab in the strip is closed', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)

    expect(store.tabCount).toBe(2)
    expect(store.activeTabId).toBe(second)
    expect(store.closeTab(second)).toBe(first)
    expect(store.activeTabId).toBe(first)
  })

  it('keeps the active tab when an inactive tab is closed', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)

    expect(store.tabCount).toBe(2)
    expect(store.closeTab(first)).toBe(second)
    expect(store.activeTabId).toBe(second)
    expect(store.tabs.map((tab) => tab.id)).toEqual([second])
  })

  it('leaves an empty registry with no active tab when the last tab is closed', () => {
    const store = useWorkspaceStore()
    const only = store.openRepositoryTab(FIRST_REPO)

    expect(store.tabCount).toBe(1)
    expect(store.closeTab(only)).toBeNull()
    expect(store.tabCount).toBe(0)
    expect(store.tabs).toEqual([])
    expect(store.activeTabId).toBeNull()
    expect(store.activeTab).toBeNull()
  })

  it('ignores a close for a tab that is not registered', () => {
    const store = useWorkspaceStore()
    const repository = useRepositoryStore()
    const only = store.openRepositoryTab(FIRST_REPO)

    expect(store.closeTab(ABSENT_TAB)).toBe(only)
    expect(store.tabCount).toBe(1)
    expect(repository.activeTabId).toBe(only)
  })
})

describe('moveTab', () => {
  it('reorders a tab to a bounded index and persists the new order', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    const third = store.openRepositoryTab(THIRD_REPO)

    expect(store.moveTab(first, 2)).toBe(true)
    expect(store.tabs.map((tab) => tab.id)).toEqual([second, third, first])
  })

  it('clamps an out-of-range target index to the last position', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)

    expect(store.moveTab(first, 99)).toBe(true)
    expect(store.tabs.map((tab) => tab.id)).toEqual([second, first])
  })

  it('clamps a negative target index to the first position', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)

    expect(store.moveTab(second, -5)).toBe(true)
    expect(store.tabs.map((tab) => tab.id)).toEqual([second, first])
  })

  it('is a no-op when the target index matches the current index', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    const order = store.tabs.map((tab) => tab.id)

    expect(store.moveTab(second, 1)).toBe(true)
    expect(store.tabs.map((tab) => tab.id)).toEqual(order)
    expect(store.moveTab(first, 0)).toBe(true)
    expect(store.tabs.map((tab) => tab.id)).toEqual(order)
  })

  it('rejects an unknown tab id without touching the order', () => {
    const store = useWorkspaceStore()
    store.openRepositoryTab(FIRST_REPO)
    store.openRepositoryTab(SECOND_REPO)
    const order = store.tabs.map((tab) => tab.id)

    expect(store.moveTab(ABSENT_TAB, 0)).toBe(false)
    expect(store.tabs.map((tab) => tab.id)).toEqual(order)
  })
})

const savedView: RepositoryTabViewRecord = {
  surface: 'changes', search: 'author:alice', graphReveal: { kind: 'commit', sha: 'chosen' },
  workingPath: 'selected.ts', workingRowKey: 'unstaged:selected.ts', diffClosed: true,
  explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerQuery: 'feature',
  graphScrollAnchor: null, diffScrollTop: 120, diffScrollLeft: 40,
  explorerCollapsed: true, inspectorCollapsed: false, focused: true,
}
const savedInspection: WorktreeInspectionViewRecord = {
  path: '/worktree', comparison: 'indexToHead', selectedPath: 'selected.ts', entries: [], files: [], error: null, pending: true,
}

describe('workspace view records', () => {
  it('keeps distinct complete view records when a repository tab is activated again', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    store.setRepositoryView(first, { ...savedView })
    store.setInspectionView(first, { ...savedInspection })
    const second = store.openRepositoryTab(SECOND_REPO)
    const secondView = { ...savedView, search: 'author:bob', workingPath: 'other.ts', graphScrollAnchor: null }
    store.setRepositoryView(second, secondView)
    expect(store.tabCount).toBe(2)
    store.activateTab(first)
    expect(store.repositoryViewFor(first)).toEqual(savedView)
    expect(store.repositoryViewFor(second)).toEqual(secondView)
    expect(store.inspectionViewFor(first)).toEqual(savedInspection)
    expect(store.inspectionViewFor(second)).toBeNull()
  })

  it('rejects late view snapshots for closed tabs and never attaches them to a reopened repository', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    store.setRepositoryView(first, { ...savedView })
    store.setInspectionView(first, { ...savedInspection })
    expect(Object.keys(store.repositoryViews)).toEqual([first])
    expect(Object.keys(store.inspectionViews)).toEqual([first])
    store.closeTab(first)
    store.setRepositoryView(first, { ...savedView })
    store.setInspectionView(first, { ...savedInspection })
    expect(store.repositoryViewFor(first)).toBeNull()
    expect(store.inspectionViewFor(first)).toBeNull()
    const reopened = store.openRepositoryTab(FIRST_REPO)
    expect(reopened).not.toBe(first)
    expect(store.repositoryViewFor(reopened)).toBeNull()
    expect(store.inspectionViewFor(reopened)).toBeNull()
  })
})

const draft: CommitDraftInput = {
  repoPath: FIRST_REPO, summary: 'Add draft retention', description: 'Keep typing across tabs.',
  amend: false, amendHeadSha: null, amendStale: false, authorOverride: null,
}

describe('commit drafts', () => {
  it('keeps one draft per tab and returns it only for the live tab and its own path', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    const firstRevision = store.setCommitDraft(first, draft)
    const secondRevision = store.setCommitDraft(second, { ...draft, repoPath: SECOND_REPO, summary: 'Other work' })

    expect(firstRevision).not.toBeNull()
    expect(secondRevision).not.toBe(firstRevision)
    store.activateTab(first)
    expect(store.commitDraftFor(first, FIRST_REPO)?.summary).toBe('Add draft retention')
    expect(store.commitDraftFor(second, SECOND_REPO)?.summary).toBe('Other work')
    expect(store.commitDraftFor(first, SECOND_REPO)).toBeNull()
    expect(store.commitDraftFor(ABSENT_TAB, FIRST_REPO)).toBeNull()
  })

  it('refuses a draft for an absent tab or a path the live tab does not own', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)

    expect(store.setCommitDraft(ABSENT_TAB, draft)).toBeNull()
    expect(store.setCommitDraft(first, { ...draft, repoPath: SECOND_REPO })).toBeNull()
    expect(store.commitDrafts[ABSENT_TAB]).toBeUndefined()
    expect(store.commitDrafts[first]).toBeUndefined()
    expect(store.setCommitDraft(first, draft)).not.toBeNull()
    expect(store.commitDrafts[first]?.repoPath).toBe(FIRST_REPO)
  })

  it('preserves exact whitespace and deletes only a truly empty draft', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const spaced = { ...draft, summary: '  ', description: '\n\t' }

    expect(store.setCommitDraft(first, spaced)).not.toBeNull()
    expect(store.commitDraftFor(first, FIRST_REPO)?.summary).toBe('  ')
    expect(store.commitDraftFor(first, FIRST_REPO)?.description).toBe('\n\t')
    expect(store.setCommitDraft(first, { ...draft, summary: '', description: '' })).toBeNull()
    expect(store.commitDrafts[first]).toBeUndefined()
    expect(store.setCommitDraft(first, { ...draft, summary: '', description: '', amend: true })).not.toBeNull()
    expect(store.setCommitDraft(first, { ...draft, summary: '', description: '', authorOverride: { name: '', email: '' } })).not.toBeNull()
  })

  it('reuses the revision of an unchanged draft and never reuses one after deletion', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const submitted = store.setCommitDraft(first, draft)

    expect(store.setCommitDraft(first, { ...draft })).toBe(submitted)
    expect(store.setCommitDraft(first, { ...draft, summary: '', description: '' })).toBeNull()
    const replacement = store.setCommitDraft(first, { ...draft, summary: 'A different draft' })
    expect(replacement).not.toBe(submitted)
    expect(submitted).not.toBeNull()
    expect(replacement).not.toBeNull()
    expect(store.clearCommitDraft(first, FIRST_REPO, submitted ?? 0)).toBe(false)
    expect(store.commitDraftFor(first, FIRST_REPO)?.summary).toBe('A different draft')
    expect(store.clearCommitDraft(first, FIRST_REPO, replacement ?? 0)).toBe(true)
    expect(store.commitDrafts[first]).toBeUndefined()
  })

  it('clears only an exact key, path and revision match', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    const revision = store.setCommitDraft(first, draft) ?? 0
    store.setCommitDraft(second, { ...draft, repoPath: SECOND_REPO })

    expect(store.clearCommitDraft(second, SECOND_REPO, revision)).toBe(false)
    expect(store.clearCommitDraft(first, SECOND_REPO, revision)).toBe(false)
    expect(store.clearCommitDraft(first, FIRST_REPO, revision + 1)).toBe(false)
    expect(store.clearCommitDraft(ABSENT_TAB, FIRST_REPO, revision)).toBe(false)
    expect(store.commitDraftFor(first, FIRST_REPO)).not.toBeNull()
    expect(store.clearCommitDraft(first, FIRST_REPO, revision)).toBe(true)
  })

  it('drops a closed tab draft and never attaches it to a reopened tab', () => {
    const store = useWorkspaceStore()
    const first = store.openRepositoryTab(FIRST_REPO)
    const second = store.openRepositoryTab(SECOND_REPO)
    const revision = store.setCommitDraft(first, draft) ?? 0
    store.setCommitDraft(second, { ...draft, repoPath: SECOND_REPO, summary: 'Other work' })

    store.closeTab(first)
    expect(store.commitDrafts[first]).toBeUndefined()
    expect(store.commitDraftFor(first, FIRST_REPO)).toBeNull()
    expect(store.setCommitDraft(first, draft)).toBeNull()
    expect(store.clearCommitDraft(first, FIRST_REPO, revision)).toBe(false)
    const reopened = store.openRepositoryTab(FIRST_REPO)
    expect(reopened).not.toBe(first)
    expect(store.commitDraftFor(reopened, FIRST_REPO)).toBeNull()
    expect(store.commitDraftFor(second, SECOND_REPO)?.summary).toBe('Other work')
  })
})

describe('parent tab links', () => {
  it('links a child tab to the tab that opened it and resolves the live parent', () => {
    const store = useWorkspaceStore()
    const parent = store.openRepositoryTab(FIRST_REPO)
    const child = store.openRepositoryTab(SECOND_REPO)

    expect(store.linkParentTab(child, parent)).toBe(true)
    expect(store.parentTabFor(child)?.id).toBe(parent)
    expect(store.parentTabFor(child)?.label).toBe('next-git-gui')
    expect(store.parentTabFor(parent)).toBeNull()
  })

  it('refuses a self link, an unknown tab and a cycle', () => {
    const store = useWorkspaceStore()
    const parent = store.openRepositoryTab(FIRST_REPO)
    const child = store.openRepositoryTab(SECOND_REPO)
    const grandchild = store.openRepositoryTab(THIRD_REPO)

    expect(store.linkParentTab(child, child)).toBe(false)
    expect(store.linkParentTab(child, ABSENT_TAB)).toBe(false)
    expect(store.linkParentTab(ABSENT_TAB, parent)).toBe(false)
    expect(store.parentTabFor(child)).toBeNull()

    expect(store.linkParentTab(child, parent)).toBe(true)
    expect(store.linkParentTab(grandchild, child)).toBe(true)
    expect(store.linkParentTab(parent, grandchild)).toBe(false)
    expect(store.parentTabFor(parent)).toBeNull()
  })

  it('reports no parent once the parent tab is closed and keeps the child usable', () => {
    const store = useWorkspaceStore()
    const parent = store.openRepositoryTab(FIRST_REPO)
    const child = store.openRepositoryTab(SECOND_REPO)
    store.linkParentTab(child, parent)

    expect(store.closeTab(parent)).toBe(child)
    expect(store.parentTabFor(child)).toBeNull()
    expect(store.tabFor(child)).not.toBeNull()
    expect(store.activeTabId).toBe(child)
  })

  it('drops the link when the child itself is closed rather than leaking it to a reopened tab', () => {
    const store = useWorkspaceStore()
    const parent = store.openRepositoryTab(FIRST_REPO)
    const child = store.openRepositoryTab(SECOND_REPO)
    store.linkParentTab(child, parent)

    store.closeTab(child)
    expect(store.parentTabs[child]).toBeUndefined()
    const reopened = store.openRepositoryTab(SECOND_REPO)
    expect(reopened).not.toBe(child)
    expect(store.parentTabFor(reopened)).toBeNull()
  })

  it('serializes the link registry as plain data', () => {
    const store = useWorkspaceStore()
    const parent = store.openRepositoryTab(FIRST_REPO)
    const child = store.openRepositoryTab(SECOND_REPO)
    store.linkParentTab(child, parent)

    expect(Object.keys(store.parentTabs)).toHaveLength(1)
    expect(JSON.parse(JSON.stringify(store.parentTabs))).toEqual({ [child]: parent })
  })
})
