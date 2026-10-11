import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { ConflictBlob, MergeConflict } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getMergeConflicts: vi.fn(), resolveMergeConflicts: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useConflictStore } = await import('@/stores/conflict')
const { useWorkspaceStore } = await import('@/stores/workspace')
const { useRepositoryStore } = await import('@/stores/repository')
const { useRebaseStore } = await import('@/stores/rebase')

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const THIRD_REPO = '/Volumes/repos/dashboard-workspace'
const FILE_MODE = 33188
const encoder = new TextEncoder()

function blob(oid: string, text: string): ConflictBlob {
  return { oid, mode: FILE_MODE, content: Array.from(encoder.encode(text)) }
}

function conflict(path: string): MergeConflict {
  return {
    path,
    ancestor: blob(`${path}-base`, 'base'),
    ours: blob(`${path}-ours`, 'ours'),
    theirs: blob(`${path}-theirs`, 'theirs'),
    hunks: [],
    editor: { content: Array.from(encoder.encode('ours')), hunks: [],
      oursProvenance: ['ours'], theirsProvenance: ['theirs'] },
  }
}

const FIRST_CONFLICT = conflict('first.txt')
const SECOND_CONFLICT = conflict('second.txt')
const THIRD_CONFLICT = conflict('third.txt')

function openTabs() {
  const workspace = useWorkspaceStore()
  const store = useConflictStore()
  const first = workspace.openRepositoryTab(FIRST_REPO)
  store.$patch({
    repoPath: FIRST_REPO, loadState: 'ready', conflicts: [FIRST_CONFLICT],
    selectedPath: FIRST_CONFLICT.path, choices: { [FIRST_CONFLICT.path]: 'ours' },
  })
  const second = workspace.openRepositoryTab(SECOND_REPO)
  store.$patch({
    repoPath: SECOND_REPO, loadState: 'ready', conflicts: [SECOND_CONFLICT],
    selectedPath: SECOND_CONFLICT.path, choices: { [SECOND_CONFLICT.path]: 'theirs' },
  })
  workspace.activateTab(first)

  expect(store.activeTabId).toBe(first)
  expect(store.repoPath).toBe(FIRST_REPO)
  expect(store.conflicts.map((entry) => entry.path)).toEqual([FIRST_CONFLICT.path])
  expect(store.choices[FIRST_CONFLICT.path]).toBe('ours')
  expect(store.tabStates[second]?.repoPath).toBe(SECOND_REPO)
  expect(store.tabStates[second]?.conflicts.map((entry) => entry.path)).toEqual([SECOND_CONFLICT.path])
  expect(store.tabStates[second]?.choices[SECOND_CONFLICT.path]).toBe('theirs')
  expect(store.conflicts.map((entry) => entry.path))
    .not.toEqual(store.tabStates[second]?.conflicts.map((entry) => entry.path))
  return { workspace, store, first, second }
}

function gatedLoad() {
  const gate = { release: (): void => undefined }
  const opened = new Promise<void>((resolve) => { gate.release = resolve })
  commands.getMergeConflicts.mockImplementation(async (repoPath: string) => {
    await opened
    return { status: 'ok', data: [conflict(`${repoPath}-late`)] }
  })
  return gate
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
})

describe('conflict tab isolation', () => {
  it('keeps two tabs\' conflicts and choices distinct in both directions', () => {
    const { workspace, store, first, second } = openTabs()

    workspace.activateTab(second)
    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.conflicts.map((entry) => entry.path)).toEqual([SECOND_CONFLICT.path])
    expect(store.choices[SECOND_CONFLICT.path]).toBe('theirs')
    expect(store.tabStates[first]?.repoPath).toBe(FIRST_REPO)
    expect(store.tabStates[first]?.conflicts.map((entry) => entry.path)).toEqual([FIRST_CONFLICT.path])
    expect(store.tabStates[first]?.choices[FIRST_CONFLICT.path]).toBe('ours')

    workspace.activateTab(first)
    expect(store.activeTabId).toBe(first)
    expect(store.repoPath).toBe(FIRST_REPO)
    expect(store.conflicts.map((entry) => entry.path)).toEqual([FIRST_CONFLICT.path])
  })

  it('closing an inactive tab preserves the active tab\'s conflict state', () => {
    const { workspace, store, first, second } = openTabs()

    const activeAfterClose = workspace.closeTab(second)

    expect(activeAfterClose).toBe(first)
    expect(store.activeTabId).toBe(first)
    expect(store.repoPath).toBe(FIRST_REPO)
    expect(store.conflicts.map((entry) => entry.path)).toEqual([FIRST_CONFLICT.path])
    expect(store.tabStates[second]).toBeUndefined()
  })

  it('closing the active tab hands off to the right neighbour', () => {
    const workspace = useWorkspaceStore()
    const store = useConflictStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    store.$patch({ repoPath: FIRST_REPO, conflicts: [FIRST_CONFLICT], choices: { [FIRST_CONFLICT.path]: 'ours' } })
    const second = workspace.openRepositoryTab(SECOND_REPO)
    store.$patch({ repoPath: SECOND_REPO, conflicts: [SECOND_CONFLICT], choices: { [SECOND_CONFLICT.path]: 'theirs' } })
    workspace.openRepositoryTab(THIRD_REPO)
    store.$patch({ repoPath: THIRD_REPO, conflicts: [THIRD_CONFLICT], choices: { [THIRD_CONFLICT.path]: 'ours' } })
    workspace.activateTab(first)

    const activeAfterClose = workspace.closeTab(first)

    expect(activeAfterClose).toBe(second)
    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.conflicts.map((entry) => entry.path)).toEqual([SECOND_CONFLICT.path])
  })

  it('closing the active last tab falls back to the left neighbour', () => {
    const workspace = useWorkspaceStore()
    const store = useConflictStore()
    workspace.openRepositoryTab(FIRST_REPO)
    store.$patch({ repoPath: FIRST_REPO, conflicts: [FIRST_CONFLICT] })
    const second = workspace.openRepositoryTab(SECOND_REPO)
    store.$patch({ repoPath: SECOND_REPO, conflicts: [SECOND_CONFLICT] })
    workspace.activateTab(second)

    const activeAfterClose = workspace.closeTab(second)

    expect(activeAfterClose).not.toBeNull()
    expect(store.activeTabId).toBe(activeAfterClose)
    expect(store.repoPath).toBe(FIRST_REPO)
  })

  it('closing the only tab hands off to null and resets the store', () => {
    const workspace = useWorkspaceStore()
    const store = useConflictStore()
    const only = workspace.openRepositoryTab(FIRST_REPO)
    store.$patch({ repoPath: FIRST_REPO, conflicts: [FIRST_CONFLICT], choices: { [FIRST_CONFLICT.path]: 'ours' } })

    const activeAfterClose = workspace.closeTab(only)

    expect(activeAfterClose).toBeNull()
    expect(store.activeTabId).toBeNull()
    expect(store.repoPath).toBeNull()
    expect(store.conflicts).toHaveLength(0)
    expect(store.choices).toEqual({})
  })

  it('parks a late-arriving loadConflicts response in its own tab instead of the tab that became active', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedLoad()

    const pending = store.loadConflicts(FIRST_REPO)
    workspace.activateTab(second)
    gate.release()
    await pending

    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.conflicts.map((entry) => entry.path)).toEqual([SECOND_CONFLICT.path])
    expect(store.tabStates[first]?.loadState).toBe('ready')
    expect(store.tabStates[first]?.conflicts.map((entry) => entry.path)).toEqual([`${FIRST_REPO}-late`])
  })

  it('drops a loadConflicts response whose tab was closed while it was in flight', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedLoad()

    const pending = store.loadConflicts(FIRST_REPO)
    workspace.activateTab(second)
    workspace.closeTab(first)
    gate.release()
    await pending

    expect(Object.keys(store.tabStates)).toHaveLength(0)
    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.conflicts.map((entry) => entry.path)).toEqual([SECOND_CONFLICT.path])
  })
})

describe('repository, conflict and rebase stores agree on tab identity', () => {
  it('each store resolves the newly opened tab id to a live slice', () => {
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const conflictStore = useConflictStore()
    const rebase = useRebaseStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    workspace.openRepositoryTab(SECOND_REPO)

    expect(repository.resolveTab(first)).not.toBeNull()
    expect(conflictStore.resolveTab(first)).not.toBeNull()
    expect(rebase.resolveTab(first)).toBe(first)
  })
})
