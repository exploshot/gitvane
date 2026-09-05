import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import { WORKING_TREE_COPY } from '@/constants/workingTree'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryStatus, Worktree } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), addWorktree: vi.fn(),
  removeWorktree: vi.fn(), pruneWorktrees: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

enableAutoUnmount(afterEach)

const current: Worktree = { path: '/repo', branchName: 'main', headOid: null, locked: false, prunable: false }
const linked: Worktree = { ...current, path: '/repo/linked', branchName: 'feature' }
const locked: Worktree = { ...linked, path: '/repo/locked', locked: true }
const prunable: Worktree = { ...linked, path: '/repo/prunable', prunable: true }
const records = [current, linked, locked, prunable]
const status: RepositoryStatus = {
  head: 'main', headSha: null, detached: false,
  entries: [
    { path: 'staged.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'unmodified' },
    { path: 'changed.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' },
    { path: 'new.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
  ],
}
const failure = { code: 'worktree', message: 'The directory cannot be removed' }

beforeEach(() => {
  vi.resetAllMocks()
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: records })
  commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
    const worktree = records.find((record) => record.path === path)
    if (worktree === undefined) throw new Error('Missing test record')
    return { status: 'ok', data: { worktree, isCurrent: path === current.path, status } }
  })
  commands.addWorktree.mockResolvedValue({ status: 'ok', data: { worktree: linked, isCurrent: false, status } })
  commands.removeWorktree.mockResolvedValue({ status: 'ok', data: { worktree: linked, isCurrent: false, status } })
  commands.pruneWorktrees.mockResolvedValue({ status: 'ok', data: [prunable] })
})

async function mountManager() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  store.repoPath = current.path
  const wrapper = mount(GcWorktreeManager, { global: { plugins: [pinia] } })
  await flushPromises()
  expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  const rows = wrapper.findAll('[data-worktree-path]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows).toHaveLength(records.length)
  return { wrapper, store }
}

type ManagerWrapper = Awaited<ReturnType<typeof mountManager>>['wrapper']

function button(wrapper: ManagerWrapper, label: string) {
  const buttons = wrapper.findAll('button')
  expect(buttons.length).toBeGreaterThan(0)
  const target = buttons.find((candidate) => candidate.text() === label)
  if (target === undefined) throw new Error(`Missing button: ${label}`)
  return target
}

describe('GcWorktreeManager', () => {
  it('renders locked as its own state', async () => {
    const { wrapper } = await mountManager()
    const badges = wrapper.findAll('[data-worktree-state="locked"]')
    expect(badges.length).toBeGreaterThan(0)
    expect(badges).toHaveLength(records.filter((record) => record.locked).length)
    expect(wrapper.get(`[data-worktree-path="${locked.path}"]`).get('[data-worktree-state="locked"]').text()).toBe(WORKTREE_COPY.locked)
    expect(wrapper.get(`[data-worktree-path="${prunable.path}"]`).find('[data-worktree-state="locked"]').exists()).toBe(false)
  })

  it('renders prunable as a distinct state', async () => {
    const { wrapper } = await mountManager()
    const badges = wrapper.findAll('[data-worktree-state="prunable"]')
    expect(badges.length).toBeGreaterThan(0)
    expect(badges).toHaveLength(records.filter((record) => record.prunable).length)
    expect(wrapper.get(`[data-worktree-path="${prunable.path}"]`).get('[data-worktree-state="prunable"]').text()).toBe(WORKTREE_COPY.prunable)
    expect(wrapper.get(`[data-worktree-path="${locked.path}"]`).find('[data-worktree-state="prunable"]').exists()).toBe(false)
  })

  it('visually identifies the current worktree and offers no remove affordance', async () => {
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${current.path}"]`)
    expect(row.attributes('data-current')).toBe('true')
    expect(row.classes()).toContain('border-ac')
    expect(row.get('[data-worktree-state="current"]').text()).toBe(WORKTREE_COPY.current)
    expect(wrapper.findAll('[data-worktree-remove]').length).toBeGreaterThan(0)
    expect(row.find('[data-worktree-remove]').exists()).toBe(false)
  })

  it('renders per-worktree status through the shared working-tree rows', async () => {
    const { wrapper } = await mountManager()
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    expect(REPOSITORY_STATUS_GROUPS.length).toBeGreaterThan(0)
    for (const row of rows) {
      const entries = row.findAllComponents(GcWorkingTreeRow)
      expect(entries.length).toBeGreaterThan(0)
      expect(entries).toHaveLength(row.findAll('[data-working-tree-row]').length)
      const groups = entries.map((entry: VueWrapper<InstanceType<typeof GcWorkingTreeRow>>) => entry.props('group'))
      expect(new Set(groups)).toEqual(new Set(REPOSITORY_STATUS_GROUPS))
      expect(row.findAll('[data-working-tree-header] [role="columnheader"]').length).toBeGreaterThan(0)
      const region = row.get('section[aria-label]')
      expect(region.attributes('aria-label')).toBe(REPOSITORY_STATUS_COPY.heading)
      expect(entries.every((entry: VueWrapper<InstanceType<typeof GcWorkingTreeRow>>) => entry.props('interactive') === false)).toBe(true)
      for (const entry of row.findAll('[data-working-tree-row]')) {
        expect(entry.findAll('button')).toHaveLength(0)
        expect(entry.html()).not.toContain(WORKING_TREE_COPY.inspect(''))
      }
    }
  })

  it('submits all three form fields through IPC', async () => {
    const { wrapper } = await mountManager()
    await wrapper.get('[name="worktreeName"]').setValue('feature')
    await wrapper.get('[name="worktreePath"]').setValue('trees/feature')
    await wrapper.get('[name="worktreeBranch"]').setValue('feature-branch')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.addWorktree).toHaveBeenCalledTimes(1)
    expect(commands.addWorktree).toHaveBeenCalledWith('/repo', 'feature', 'trees/feature', 'feature-branch')
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it.each(['worktreeName', 'worktreePath', 'worktreeBranch'])('rejects an empty %s in the form', async (emptyField) => {
    const { wrapper } = await mountManager()
    const inputs = wrapper.findAll('input')
    expect(inputs.length).toBeGreaterThan(0)
    for (const input of inputs) await input.setValue(input.attributes('name') === emptyField ? '' : 'feature')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.addWorktree).not.toHaveBeenCalled()
    expect(wrapper.get('[role="alert"]').text()).toContain(WORKTREE_COPY.required)
  })

  it.each(['remove', 'prune'] as const)('names the exact path in %s confirmation and cancels without mutation IPC', async (kind) => {
    const { wrapper } = await mountManager()
    if (kind === 'remove') await wrapper.get(`[data-worktree-path="${linked.path}"] [data-worktree-remove]`).trigger('click')
    else await button(wrapper, WORKTREE_COPY.prune).trigger('click')
    const confirmation = wrapper.get('[role="alertdialog"]')
    expect(confirmation.text()).toContain(kind === 'remove' ? linked.path : prunable.path)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    expect(commands.pruneWorktrees).not.toHaveBeenCalled()
    await button(wrapper, WORKTREE_COPY.cancel).trigger('click')
    await flushPromises()
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    expect(commands.pruneWorktrees).not.toHaveBeenCalled()
  })

  it.each(['remove', 'prune'] as const)('executes %s only after confirmation and refreshes', async (kind) => {
    const { wrapper } = await mountManager()
    if (kind === 'remove') await wrapper.get(`[data-worktree-path="${linked.path}"] [data-worktree-remove]`).trigger('click')
    else await button(wrapper, WORKTREE_COPY.prune).trigger('click')
    await button(wrapper, WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    if (kind === 'remove') {
      expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
      expect(commands.removeWorktree).toHaveBeenCalledWith('/repo', linked.path)
    } else {
      expect(commands.pruneWorktrees).toHaveBeenCalledTimes(1)
      expect(commands.pruneWorktrees).toHaveBeenCalledWith('/repo')
    }
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it('renders a typed failed mutation without removing the worktree row', async () => {
    const { wrapper } = await mountManager()
    commands.removeWorktree.mockResolvedValue({ status: 'error', error: failure })
    await wrapper.get(`[data-worktree-path="${linked.path}"] [data-worktree-remove]`).trigger('click')
    await button(wrapper, WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toContain(failure.code)
    expect(wrapper.get('[role="alert"]').text()).toContain(failure.message)
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(records.length)
    expect(wrapper.find(`[data-worktree-path="${linked.path}"]`).exists()).toBe(true)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  })

  it('renders missing-directory status errors while retaining the prune action', async () => {
    commands.getWorktreeState.mockResolvedValue({ status: 'error', error: failure })
    const { wrapper } = await mountManager()
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    for (const row of rows) {
      expect(row.get('[role="alert"]').text()).toContain(failure.message)
      expect(row.find('[data-worktree-remove]').exists()).toBe(false)
    }
    expect(button(wrapper, WORKTREE_COPY.prune).attributes('disabled')).toBeUndefined()
  })
})
