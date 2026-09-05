import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import AheadBehind from '@/components/molecules/AheadBehind.vue'
import EmptyState from '@/components/molecules/EmptyState.vue'
import GcWorkspaceRow from '@/components/molecules/GcWorkspaceRow.vue'
import GcWorkspaceSection from '@/components/molecules/GcWorkspaceSection.vue'
import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import type { BranchRef, RepositoryStatus, Worktree, WorktreeState } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRepositoryStore } = await import('@/stores/repository')

enableAutoUnmount(afterEach)

type RowWrapper = VueWrapper<InstanceType<typeof GcWorkspaceRow>>
type SectionWrapper = VueWrapper<InstanceType<typeof GcWorkspaceSection>>
type EmptyWrapper = VueWrapper<InstanceType<typeof EmptyState>>

const REPO_PATH = '/tmp/next-git-gui'
const REPO_NAME = 'next-git-gui'
const HEAD_SHA = 'a'.repeat(40)
const AHEAD = 2
const BEHIND = 1
const ROOT_BRANCH = 'main'
const LINKED_BRANCH = 'feature/pool'
const REMOTE_NAME = 'origin'
const SECTION_LABELS = [
  REPOSITORY_COPY.local, REPOSITORY_COPY.remotes, REPOSITORY_COPY.worktrees,
  REPOSITORY_COPY.tags, REPOSITORY_COPY.stashes,
]

const status: RepositoryStatus = { head: ROOT_BRANCH, headSha: HEAD_SHA, detached: false, entries: [] }
const rootWorktree: Worktree = {
  path: REPO_PATH, branchName: ROOT_BRANCH, headOid: HEAD_SHA, locked: false, prunable: false,
}
const linkedWorktree: Worktree = { ...rootWorktree, path: `${REPO_PATH}/pool`, branchName: LINKED_BRANCH }
const worktrees = [rootWorktree, linkedWorktree]
const worktreeState = (worktree: Worktree): WorktreeState => ({
  worktree, isCurrent: worktree.path === REPO_PATH, status,
})

const head: BranchRef = {
  ...makeBranch(ROOT_BRANCH, HEAD_SHA), isHead: true, upstream: `${REMOTE_NAME}/${ROOT_BRANCH}`,
  ahead: AHEAD, behind: BEHIND,
}
const feature: BranchRef = makeBranch('feature/detail-panel', HEAD_SHA)
const remote: BranchRef = makeBranch(`${REMOTE_NAME}/${ROOT_BRANCH}`, HEAD_SHA, 'remoteBranch')
const tag: BranchRef = makeBranch('v0.1.0', HEAD_SHA, 'tag')

beforeEach(() => {
  vi.resetAllMocks()
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: worktrees })
  commands.getWorktreeState.mockImplementation(async (_repoPath: string, path: string) => {
    const worktree = worktrees.find((candidate) => candidate.path === path)
    if (worktree === undefined) throw new Error('The worktree fixture is missing')
    return { status: 'ok', data: worktreeState(worktree) }
  })
  localStorage.clear()
})

function mountSidebar() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcWorkspaceSidebar, { global: { plugins: [pinia] } })
  return { store, wrapper }
}

describe('GcWorkspaceSidebar', () => {
  it('shows every section empty before a repository is open, without inventing data', () => {
    const { wrapper } = mountSidebar()
    expect(wrapper.text()).toContain(REPOSITORY_COPY.workspace)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noRepositoryOpen)
    const labels = wrapper.findAllComponents(GcWorkspaceSection)
      .map((section: SectionWrapper) => section.props('label'))
    expect(labels.length).toBeGreaterThan(0)
    expect(labels).toEqual(SECTION_LABELS)
    const empties = wrapper.findAllComponents(EmptyState)
    expect(empties.length).toBeGreaterThan(0)
    expect(empties).toHaveLength(SECTION_LABELS.length)
    expect(wrapper.findAllComponents(GcWorkspaceRow)).toHaveLength(0)
    expect(commands.listWorktrees).not.toHaveBeenCalled()
  })

  it('always reports stashes as unavailable and names the missing command', () => {
    const { wrapper } = mountSidebar()
    const stashes = wrapper.findAllComponents(EmptyState)
      .filter((empty: EmptyWrapper) => empty.props('icon') === 'stash')
    expect(stashes).toHaveLength(1)
    expect(stashes[0]!.props('line')).toBe(REPOSITORY_COPY.noStashes)
    expect(stashes[0]!.props('detail')).toBe(REPOSITORY_COPY.noStashCommand)
  })

  it('splits branches into local, remote and tag sections and highlights HEAD', async () => {
    const { store, wrapper } = mountSidebar()
    store.$patch({ repoPath: REPO_PATH, branches: [head, feature, remote, tag], loadState: 'ready' })
    await nextTick()
    await flushPromises()

    expect(wrapper.text()).toContain(REPO_NAME)
    const rows = wrapper.findAllComponents(GcWorkspaceRow)
    const labels = rows.map((row: RowWrapper) => row.props('label'))
    expect(labels.length).toBeGreaterThan(0)
    expect(labels).toEqual([
      head.name, feature.name, remote.name, ROOT_BRANCH, LINKED_BRANCH, tag.name,
    ])

    const headRow = rows.find((row: RowWrapper) => row.props('icon') === 'branch' && row.props('label') === head.name)
    expect(headRow).toBeDefined()
    expect(headRow!.props('state')).toBe('current')
    expect(headRow!.text()).toContain(`${SHELL_COPY.ahead}${AHEAD}`)
    expect(headRow!.text()).toContain(`${SHELL_COPY.behind}${BEHIND}`)
    expect(wrapper.findAllComponents(AheadBehind).length).toBeGreaterThan(0)

    const remoteSection = wrapper.findAllComponents(GcWorkspaceSection)
      .find((section: SectionWrapper) => section.props('label') === REPOSITORY_COPY.remotes)
    expect(remoteSection).toBeDefined()
    expect(remoteSection!.props('meta')).toBe(REPOSITORY_COPY.remoteMeta([REMOTE_NAME]))
  })

  it('loads worktrees for the open repository and marks the current one', async () => {
    const { store, wrapper } = mountSidebar()
    store.repoPath = REPO_PATH
    await nextTick()
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(commands.listWorktrees).toHaveBeenCalledWith(REPO_PATH)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    const rows = wrapper.findAllComponents(GcWorkspaceRow)
      .filter((row: RowWrapper) => row.props('icon') === 'worktree')
    expect(rows).toHaveLength(worktrees.length)
    expect(rows.map((row: RowWrapper) => row.props('state'))).toEqual(['current', 'default'])
  })

  it('keeps the worktree section empty when the core rejects the listing', async () => {
    commands.listWorktrees.mockResolvedValue({ status: 'error', error: { code: 'worktree', message: 'No worktrees' } })
    const { store, wrapper } = mountSidebar()
    store.repoPath = REPO_PATH
    await nextTick()
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(store.worktreeError?.code).toBe('worktree')
    const empties = wrapper.findAllComponents(EmptyState)
      .filter((empty: EmptyWrapper) => empty.props('icon') === 'worktree')
    expect(empties).toHaveLength(1)
    expect(empties[0]!.props('line')).toBe(REPOSITORY_COPY.noWorktrees)
  })
})
