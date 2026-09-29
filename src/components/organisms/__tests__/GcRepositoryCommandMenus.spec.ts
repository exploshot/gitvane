import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { REPOSITORY_COMMAND_KINDS } from '@/constants/repositoryCommands'
import { REPOSITORY_HEADER_COPY as copy } from '@/constants/repositoryHeader'
import { useRepositoryStore } from '@/stores/repository'

const commands = vi.hoisted(() => ({ createBranch: vi.fn(), listRemotes: vi.fn() }))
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

beforeEach(() => { vi.resetAllMocks() })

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
    expect(document.activeElement).toBe(wrapper.get('.delete-branch select').element)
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
  it('collapses every command into one overflow menu instead of inline buttons', async () => {
    const wrapper = setup({ compact: true })
    expect(REPOSITORY_COMMAND_KINDS.length).toBeGreaterThan(0)
    for (const kind of REPOSITORY_COMMAND_KINDS) expect(wrapper.find(`[data-ui="repo.command.${kind}"]`).exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.command.branch-menu"]').exists()).toBe(false)
    await wrapper.get('[data-ui="repo.command.overflow"] button').trigger('click')
    await flushPromises()
    const overflow = REPOSITORY_COMMAND_KINDS.map(kind => menuItem(`repo.overflow.${kind}`))
    expect(overflow).toHaveLength(REPOSITORY_COMMAND_KINDS.length)
    expect(menuItem('repo.branch-menu.rebase').textContent?.trim()).toBe(copy.rebaseInteractive)
    expect(menuItem('repo.branch-menu.compare').textContent?.trim()).toBe(copy.compareWithCurrent)
  })

  it('reports a pending command on the commands root so compact callers can wait for it', async () => {
    let complete!: (value: unknown) => void
    commands.createBranch.mockReturnValue(new Promise(resolve => { complete = resolve }))
    const wrapper = setup({ compact: true })
    const root = wrapper.get('[data-ui="repo.commands"]')
    expect(root.attributes('data-busy')).toBeUndefined()
    await wrapper.get('[data-ui="repo.command.overflow"] button').trigger('click')
    await flushPromises()
    menuItem('repo.overflow.branch').click()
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

  it('opens a command panel anchored to the overflow trigger', async () => {
    const wrapper = setup({ compact: true })
    const trigger = wrapper.get<HTMLButtonElement>('[data-ui="repo.command.overflow"] button')
    await trigger.trigger('click')
    await flushPromises()
    menuItem('repo.overflow.branch').click()
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    await wrapper.get('.command-panel header button').trigger('click')
    expect(wrapper.find('.command-panel').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)
  })
})
