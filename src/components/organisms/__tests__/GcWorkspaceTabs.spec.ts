import { enableAutoUnmount, flushPromises, mount, type DOMWrapper, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcWorkspaceTabs from '@/components/organisms/GcWorkspaceTabs.vue'
import { CLOSED_TAB_COUNT_DELTA, NEXT_TAB_OFFSET, PREVIOUS_TAB_OFFSET, WORKSPACE_TAB_COPY } from '@/constants/workspace'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const THIRD_REPO = '/Volumes/repos/store'

enableAutoUnmount(afterEach)

function setup() {
  const pinia = createPinia()
  const shell = useShellStore(pinia)
  const workspace = useWorkspaceStore(pinia)
  workspace.openRepositoryTab(FIRST_REPO)
  workspace.openRepositoryTab(SECOND_REPO)
  workspace.openRepositoryTab(THIRD_REPO)
  const wrapper = mount(GcWorkspaceTabs, { attachTo: document.body, global: { plugins: [pinia] } })
  return { wrapper, shell, workspace }
}

function members(wrapper: VueWrapper): DOMWrapper<Element>[] {
  return wrapper.findAll('[data-member-id]')
}

function closeButton(wrapper: VueWrapper, tabId: string) {
  return wrapper.get(`[data-tab-id="${tabId}"] [data-ui="workspace-tab-close"]`)
}

describe('GcWorkspaceTabs', () => {
  it('renders one member per open tab plus the Dashboard member, in tabs order', () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const rows = members(wrapper)
    expect(rows).toHaveLength(workspace.tabCount + 1)
    expect(rows[0]?.attributes('data-member-id')).toBe('dashboard')
    expect(rows.slice(1).map((row) => row.attributes('data-member-id'))).toEqual(workspace.tabs.map((tab) => tab.id))
  })

  it('marks exactly the active repository tab current when activeView is repository', async () => {
    const { wrapper, shell, workspace } = setup()
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(target.id)
    shell.setActiveView('repository')
    await nextTick()
    const current = wrapper.findAll('[aria-current="true"]')
    expect(current).toHaveLength(1)
    expect(current[0]?.attributes('data-member-id')).toBe(target.id)
  })

  it('marks only the Dashboard member current when activeView is home', async () => {
    const { wrapper, shell, workspace } = setup()
    const target = workspace.tabs[0]
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(target.id)
    shell.setActiveView('home')
    await nextTick()
    const current = wrapper.findAll('[aria-current="true"]')
    expect(current).toHaveLength(1)
    expect(current[0]?.attributes('data-member-id')).toBe('dashboard')
  })

  it('marks no member current when activeView is agents, while still rendering every member', async () => {
    const { wrapper, shell, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    shell.setActiveView('agents')
    await nextTick()
    expect(wrapper.findAll('[aria-current="true"]')).toHaveLength(0)
    expect(members(wrapper)).toHaveLength(workspace.tabCount + 1)
  })

  it('activates an inactive repository member through the composable on click', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.setActiveView('home')
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    expect(workspace.activeTabId).not.toBe(target.id)
    await wrapper.get(`[data-member-id="${target.id}"]`).trigger('click')
    expect(workspace.activeTabId).toBe(target.id)
    expect(shell.activeView).toBe('repository')
  })

  it('selecting the Dashboard member switches to home without disturbing the active tab', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.setActiveView('repository')
    const activeBefore = workspace.activeTabId
    expect(activeBefore).not.toBeNull()
    await wrapper.get('[data-member-id="dashboard"]').trigger('click')
    expect(shell.activeView).toBe('home')
    expect(workspace.activeTabId).toBe(activeBefore)
  })

  it('closing an inactive member drops exactly one member without touching the active tab', async () => {
    const { wrapper, workspace } = setup()
    const activeBefore = workspace.activeTabId
    const inactive = workspace.tabs.find((tab) => tab.id !== activeBefore)
    if (inactive === undefined) throw new Error('Missing fixture tab')
    const countBefore = workspace.tabCount
    const memberCountBefore = members(wrapper).length
    await closeButton(wrapper, inactive.id).trigger('click')
    await flushPromises()
    expect(workspace.activeTabId).toBe(activeBefore)
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
    expect(members(wrapper)).toHaveLength(memberCountBefore - CLOSED_TAB_COUNT_DELTA)
  })

  it('closing the active member activates its predicted successor and moves focus there', async () => {
    const { wrapper, workspace } = setup()
    const activeId = workspace.activeTabId
    if (activeId === null) throw new Error('Missing active tab')
    const closedIndex = workspace.tabs.findIndex((tab) => tab.id === activeId)
    const predictedSuccessor = workspace.tabs[closedIndex + NEXT_TAB_OFFSET]
      ?? workspace.tabs[closedIndex - PREVIOUS_TAB_OFFSET]
      ?? null
    if (predictedSuccessor === null) throw new Error('Fixture requires a successor')
    await closeButton(wrapper, activeId).trigger('click')
    await flushPromises()
    expect(workspace.activeTabId).toBe(predictedSuccessor.id)
    expect(wrapper.get(`[data-member-id="${predictedSuccessor.id}"]`).element).toBe(document.activeElement)
  })

  it('closing a middle tab activates the tab after it and moves focus there', async () => {
    const { wrapper, workspace } = setup()
    const middleIndex = Math.trunc(workspace.tabCount / 2)
    expect(middleIndex).toBeGreaterThan(0)
    expect(middleIndex).toBeLessThan(workspace.tabCount - 1)
    const middle = workspace.tabs[middleIndex]
    if (middle === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(middle.id)
    await nextTick()
    const expectedSuccessor = workspace.tabs[middleIndex + NEXT_TAB_OFFSET]
    if (expectedSuccessor === undefined) throw new Error('Fixture requires a tab after the middle tab')
    await closeButton(wrapper, middle.id).trigger('click')
    await flushPromises()
    expect(workspace.activeTabId).toBe(expectedSuccessor.id)
    expect(wrapper.get(`[data-member-id="${expectedSuccessor.id}"]`).element).toBe(document.activeElement)
  })

  it('closing the last repository member returns the shell to home with zero repository members', async () => {
    const pinia = createPinia()
    const shell = useShellStore(pinia)
    const workspace = useWorkspaceStore(pinia)
    const onlyId = workspace.openRepositoryTab(FIRST_REPO)
    expect(workspace.tabCount).toBe(1)
    shell.setActiveView('repository')
    const wrapper = mount(GcWorkspaceTabs, { attachTo: document.body, global: { plugins: [pinia] } })
    await closeButton(wrapper, onlyId).trigger('click')
    await flushPromises()
    expect(workspace.tabCount).toBe(0)
    expect(wrapper.findAll('[data-ui="workspace-tab-member"]')).toHaveLength(0)
    expect(shell.activeView).toBe('home')
  })

  it('renders an unavailable tab as disabled and inoperable, but keeps the close button enabled', async () => {
    const { wrapper, shell, workspace } = setup()
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.setTabAvailability(target.id, false)
    await nextTick()
    const member = wrapper.get(`[data-member-id="${target.id}"]`)
    expect(member.attributes('disabled')).toBeDefined()
    const activeBefore = workspace.activeTabId
    const viewBefore = shell.activeView
    await member.trigger('click')
    expect(workspace.activeTabId).toBe(activeBefore)
    expect(shell.activeView).toBe(viewBefore)
    const countBefore = workspace.tabCount
    await closeButton(wrapper, target.id).trigger('click')
    await flushPromises()
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
  })

  it('names the tab in its close button accessible name', () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    for (const tab of workspace.tabs) {
      const label = closeButton(wrapper, tab.id).attributes('aria-label')
      expect(label).toBe(WORKSPACE_TAB_COPY.closeTabLabel(tab.label))
      expect(label).toContain(tab.label)
    }
  })
})
