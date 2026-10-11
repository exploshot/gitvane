import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'

import GcNavigationHistory from '@/components/molecules/GcNavigationHistory.vue'
import { NAVIGATION_COPY } from '@/constants/shell'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const BACK_SELECTOR = '[data-ui="navigation-history.back"]'
const FORWARD_SELECTOR = '[data-ui="navigation-history.forward"]'
const BACK_ROTATION = 'rotate-90'
const FORWARD_ROTATION = '-rotate-90'

function setup() {
  const pinia = createPinia()
  const shell = useShellStore(pinia)
  const workspace = useWorkspaceStore(pinia)
  const wrapper = mount(GcNavigationHistory, { props: {
    canGoBack: shell.canGoBack,
    canGoForward: shell.canGoForward,
    onBack: () => shell.goBack(),
    onForward: () => shell.goForward(),
  } })
  const sync = () => wrapper.setProps({ canGoBack: shell.canGoBack, canGoForward: shell.canGoForward })
  return { wrapper, shell, workspace, sync }
}

describe('GcNavigationHistory', () => {
  it('disables both buttons and labels them from NAVIGATION_COPY with no navigable history', () => {
    const { wrapper } = setup()
    const back = wrapper.get(BACK_SELECTOR)
    const forward = wrapper.get(FORWARD_SELECTOR)
    expect(back.attributes('disabled')).toBeDefined()
    expect(forward.attributes('disabled')).toBeDefined()
    expect(back.attributes('aria-label')).toBe(NAVIGATION_COPY.back)
    expect(forward.attributes('aria-label')).toBe(NAVIGATION_COPY.forward)
  })

  it('renders the two chevrons with distinct rotations', () => {
    const { wrapper } = setup()
    const back = wrapper.get(`${BACK_SELECTOR} svg`).classes()
    const forward = wrapper.get(`${FORWARD_SELECTOR} svg`).classes()
    expect(back).toContain(BACK_ROTATION)
    expect(back).not.toContain(FORWARD_ROTATION)
    expect(forward).toContain(FORWARD_ROTATION)
    expect(forward).not.toContain(BACK_ROTATION)
  })

  it('enables back after a navigation and calls through to shell.goBack on click', async () => {
    const { wrapper, shell, workspace, sync } = setup()
    workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate({ view: 'repository', surface: 'rebase' })
    await sync()
    const back = wrapper.get(BACK_SELECTOR)
    expect(back.attributes('disabled')).toBeUndefined()
    const goBack = vi.spyOn(shell, 'goBack')
    await back.trigger('click')
    expect(goBack).toHaveBeenCalledTimes(1)
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.canGoForward).toBe(true)
  })

  it('drops the forward disabled attribute once a future exists and calls through to shell.goForward on click', async () => {
    const { wrapper, shell, workspace, sync } = setup()
    workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate({ view: 'repository', surface: 'rebase' })
    await sync()
    expect(wrapper.get(FORWARD_SELECTOR).attributes('disabled')).toBeDefined()
    shell.goBack()
    await sync()
    expect(shell.canGoForward).toBe(true)
    const forward = wrapper.get(FORWARD_SELECTOR)
    expect(forward.attributes('disabled')).toBeUndefined()
    const goForward = vi.spyOn(shell, 'goForward')
    await forward.trigger('click')
    expect(goForward).toHaveBeenCalledTimes(1)
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.canGoForward).toBe(false)
  })

  it('leaves the destination untouched when a disabled control is pressed', async () => {
    const { wrapper, shell, workspace } = setup()
    workspace.openRepositoryTab(FIRST_REPO)
    const viewBefore = shell.activeView
    const surfaceBefore = shell.repositorySurface
    const goBack = vi.spyOn(shell, 'goBack')
    const goForward = vi.spyOn(shell, 'goForward')

    await wrapper.get(BACK_SELECTOR).trigger('click')
    await wrapper.get(FORWARD_SELECTOR).trigger('click')

    expect(goBack).not.toHaveBeenCalled()
    expect(goForward).not.toHaveBeenCalled()
    expect(shell.activeView).toBe(viewBefore)
    expect(shell.repositorySurface).toBe(surfaceBefore)
    expect(shell.past.length).toBe(0)
    expect(shell.future.length).toBe(0)
  })
})
