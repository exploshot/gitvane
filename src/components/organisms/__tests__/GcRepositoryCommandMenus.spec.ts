import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { REPOSITORY_COMMAND_COPY, REPOSITORY_COMMAND_KINDS } from '@/constants/repositoryCommands'
import { REPOSITORY_HEADER_COPY as copy } from '@/constants/repositoryHeader'
import { useRepositoryStore } from '@/stores/repository'

import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
const commands = vi.hoisted(() => ({ createBranch: vi.fn(), listRemotes: vi.fn(), getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

function setup(props: { compact?: boolean; locked?: boolean } = {}) {
  const pinia = createPinia()
  useRepositoryStore(pinia).$patch({ repoPath: '/repo', loadState: 'ready', status: {
    head: 'main', headSha: 'a'.repeat(40), detached: false, entries: [],
  } })
  return mount(GcRepositoryCommands, { props, attachTo: document.body, global: { plugins: [pinia] } })
}

function menuItems(): HTMLButtonElement[] {
  return Array.from(document.querySelectorAll<HTMLButtonElement>('[data-ui="menu-button.panel"] [role="menuitem"]'))
}

function menuItem(dataUi: string): HTMLButtonElement {
  const item = document.querySelector<HTMLButtonElement>(`[data-ui="menu-button.panel"] [data-ui="${dataUi}"]`)
  if (item === null) throw new Error(`menu item ${dataUi} missing`)
  return item
}

beforeEach(() => { vi.resetAllMocks(); mockRepositoryCommandOptions(commands) })

describe('branch toolbar menu', () => {
  it('lists new, rebase, compare and delete entries in order', async () => {
    const wrapper = setup()
    await wrapper.get('[data-ui="repo.command.branch-menu"] button').trigger('click')
    await flushPromises()
    const items = menuItems()
    expect(items).toHaveLength(4)
    expect(items.map(item => item.textContent?.trim())).toEqual([copy.newBranch, copy.rebaseInteractive, copy.compareWithCurrent, copy.deleteBranch])
  })

  it('emits the rebase and compare modes from their entries', async () => {
    const wrapper = setup()
    await wrapper.get('[data-ui="repo.command.branch-menu"] button').trigger('click')
    await flushPromises()
    menuItem('repo.branch-menu.rebase').click()
    await wrapper.get('[data-ui="repo.command.branch-menu"] button').trigger('click')
    await flushPromises()
    menuItem('repo.branch-menu.compare').click()
    expect(wrapper.emitted('rebaseInteractive')).toHaveLength(1)
    expect(wrapper.emitted('compareWithCurrent')).toHaveLength(1)
  })

  it('opens the branch panel from New branch and focuses the delete form from Delete branch', async () => {
    const wrapper = setup()
    await wrapper.get('[data-ui="repo.command.branch-menu"] button').trigger('click')
    await flushPromises()
    menuItem('repo.branch-menu.new').click()
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    expect(document.activeElement).toBe(wrapper.get('form:not(.delete-branch) input').element)
    await wrapper.get('.command-panel header button').trigger('click')
    await wrapper.get('[data-ui="repo.command.branch-menu"] button').trigger('click')
    await flushPromises()
    menuItem('repo.branch-menu.delete').click()
    await flushPromises()
    expect(document.activeElement).toBe(wrapper.get('.delete-branch [role="combobox"]').element)
  })

  it('disables every command while a focused mode locks the toolbar', () => {
    const wrapper = setup({ locked: true })
    const buttons = REPOSITORY_COMMAND_KINDS.map(kind => wrapper.get(`[data-ui="repo.command.${kind}"]`))
    expect(buttons).toHaveLength(5)
    for (const button of buttons) expect(button.attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="repo.command.branch-menu"] button').attributes('disabled')).toBeDefined()
  })
})

describe('narrow-width overflow', () => {
  it('keeps local actions and Fetch visible while grouping Pull and Push', async () => {
    const wrapper = setup({ compact: true })
    expect(REPOSITORY_COMMAND_KINDS.length).toBeGreaterThan(0)
    for (const kind of ['commit', 'branch', 'fetch']) expect(wrapper.find(`[data-ui="repo.command.${kind}"]`).exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.command.branch-menu"]').exists()).toBe(true)
    await wrapper.get('[data-ui="repo.command.overflow"] button').trigger('click')
    await flushPromises()
    expect(menuItem('repo.overflow.pull').textContent?.trim()).toBe(REPOSITORY_COMMAND_COPY.pull)
    expect(menuItem('repo.overflow.push').textContent?.trim()).toBe(REPOSITORY_COMMAND_COPY.push)
    expect(document.querySelectorAll('[data-ui="repo.overflow.pull"], [data-ui="repo.overflow.push"]')).toHaveLength(2)
  })

  it('reports a pending command on the commands root so compact callers can wait for it', async () => {
    let complete!: (value: unknown) => void
    commands.createBranch.mockReturnValue(new Promise(resolve => { complete = resolve }))
    const wrapper = setup({ compact: true })
    const root = wrapper.get('[data-ui="repo.commands"]')
    expect(root.attributes('data-busy')).toBeUndefined()
    await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('form:not(.delete-branch) input')
    expect(inputs).toHaveLength(2)
    await inputs[0]!.setValue('topic')
    await inputs[1]!.setValue('a'.repeat(40))
    await wrapper.get('form:not(.delete-branch)').trigger('submit')
    await nextTick()
    expect(commands.createBranch).toHaveBeenCalledTimes(1)
    expect(root.attributes('data-busy')).toBe('true')
    complete({ status: 'error', error: { code: 'git', message: 'Operation refused' } })
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.commands"]').attributes('data-busy')).toBeUndefined()
  })

  it('opens a command panel anchored to the split menu trigger', async () => {
    const wrapper = setup({ compact: true })
    const trigger = wrapper.get<HTMLButtonElement>('[data-ui="repo.command.overflow"] button')
    await trigger.trigger('click')
    await flushPromises()
    menuItem('repo.overflow.options.pull').click()
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    await wrapper.get('.command-panel header button').trigger('click')
    expect(wrapper.find('.command-panel').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)
  })
})
