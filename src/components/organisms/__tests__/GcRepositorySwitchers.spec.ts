import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcKeyboardShortcutsModal from '@/components/organisms/GcKeyboardShortcutsModal.vue'
import GcRepositorySwitchers from '@/components/organisms/GcRepositorySwitchers.vue'
import { useMessagesStore } from '@/stores/messages'
import GcWorkspaceTab from '@/components/organisms/GcWorkspaceTab.vue'
import { makeBranch, childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { SWITCHER_COPY } from '@/constants/repositorySwitchers'
import { commands } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
beforeEach(() => { localStorage.clear(); vi.clearAllMocks() })
afterEach(() => { vi.restoreAllMocks() })

function mountSwitchers() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const recent = useRecentRepositories(pinia)
  const current = { ...makeBranch('main', childCommit.sha), isHead: true }
  const feature = { ...makeBranch('feature', childCommit.sha), isHead: false }
  store.$patch({ repoPath: '/repos/current', loadState: 'ready', branches: [current, feature], branchesLoaded: true })
  recent.recordRepository('/repos/current')
  recent.recordRepository('/another/same name ')
  const wrapper = mount(GcRepositorySwitchers, { attachTo: document.body, global: { plugins: [pinia] } })
  return { wrapper, store, feature, workspace: useWorkspaceStore(pinia), pinia }
}
function popup(): HTMLElement {
  const panel = document.querySelector<HTMLElement>('.repository-switch-menu')
  if (panel === null) throw new Error('Expected open switcher')
  return panel
}
async function search(value: string) {
  const input = popup().querySelector('input')!
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}

describe('GcRepositorySwitchers', () => {
  it('keeps the full branch name available in its tooltip', async () => {
    const { wrapper, store } = mountSwitchers()
    const longName = 'feature/repository-quality-assurance'
    store.branches = [{ ...makeBranch(longName, childCommit.sha), isHead: true }]
    await flushPromises()
    const trigger = wrapper.get('[data-ui="branch.switch"]')
    trigger.element.parentElement?.dispatchEvent(new MouseEvent('mouseenter'))
    await flushPromises()
    expect(document.getElementById(trigger.attributes('aria-describedby') ?? '')?.textContent).toContain(longName)
    await trigger.trigger('click')
    expect(popup().querySelector('[data-branch-target]')?.getAttribute('title')).toContain(longName)
  })

  it('distinguishes a pending branch read and lost session from detached HEAD', async () => {
    const { wrapper, store } = mountSwitchers()
    store.$patch({ branches: [], branchesLoaded: false })
    await flushPromises()
    expect(wrapper.get('[data-ui="branch.switch"]').text()).toContain(SWITCHER_COPY.branches)
    expect(wrapper.get('[data-ui="branch.switch"]').text()).not.toMatch(/Loading branches/i)
    expect(wrapper.text()).not.toContain(SWITCHER_COPY.detached)
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    expect(popup().querySelector('h2')?.classList.contains('text-gc-13')).toBe(true)
    expect(popup().textContent).not.toMatch(/Loading branches/i)
    expect(popup().textContent).not.toContain(SWITCHER_COPY.noBranches)

    store.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    await flushPromises()
    expect(wrapper.get('[data-ui="branch.switch"]').text()).toContain(SWITCHER_COPY.branches)
    expect(wrapper.text()).not.toContain('Session lost')
    expect(wrapper.text()).not.toContain(SWITCHER_COPY.detached)
  })

  it('shows a failed branch read instead of reporting no matching branches', async () => {
    const { wrapper, store } = mountSwitchers()
    store.$patch({ branches: [], branchLoadError: { code: 'git', message: 'Branch scan failed' } })
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    expect(popup().querySelector('[role="alert"]')).toBeNull()
    expect(popup().textContent).not.toContain('Branch scan failed')
    expect(popup().textContent).not.toContain(SWITCHER_COPY.noBranches)
    expect(popup().querySelectorAll('[data-branch-target]')).toHaveLength(0)
  })

  it('escapes bidi controls in recent and active repository labels while opening the original path', async () => {
    const { wrapper, store, workspace, pinia } = mountSwitchers()
    const controls = ['\u061c', '\u200e', '\u200f', '\u202a', '\u202b', '\u202c', '\u202d', '\u202e', '\u2066', '\u2067', '\u2068', '\u2069']
    const path = `/qa/${controls.join('')}evil`
    const escaped = '\\u061C\\u200E\\u200F\\u202A\\u202B\\u202C\\u202D\\u202E\\u2066\\u2067\\u2068\\u2069'
    useRecentRepositories().recordRepository(path)
    store.repoPath = path
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.switch"]').text()).toContain(`${escaped}evil`)
    wrapper.get('[data-ui="repo.switch"]').element.parentElement?.dispatchEvent(new MouseEvent('mouseenter'))
    await flushPromises()
    const triggerTooltip = wrapper.get('[data-ui="repo.switch"]').attributes('aria-describedby')
    expect(document.getElementById(triggerTooltip ?? '')?.textContent).toContain(`/qa/${escaped}evil`)

    await wrapper.get('[data-ui="repo.switch"]').trigger('click')
    expect(popup().classList.contains('gc-surface--island')).toBe(true)
    const option = [...popup().querySelectorAll<HTMLButtonElement>('[data-repository-path]')]
      .find(button => button.dataset.repositoryPath === path)
    if (option === undefined) throw new Error('Expected bidi repository option')
    expect(option.querySelector('b')?.textContent).toBe(`${escaped}evil`)
    expect(option.querySelector('[data-ui="repo.switch.option.path"]')?.textContent).toBe(`/qa/${escaped}evil`)
    const tooltip = option.getAttribute('title')
    expect(tooltip).toContain(`/qa/${escaped}evil`)
    for (const control of controls) {
      expect(option.textContent).not.toContain(control)
      expect(tooltip?.textContent).not.toContain(control)
    }

    store.repoPath = '/repos/current'
    vi.spyOn(store, 'loadRepository').mockResolvedValue({ status: 'ready' })
    option.click()
    await flushPromises()
    const opened = workspace.repositoryTabFor(path)
    if (opened === null) throw new Error('Expected opened repository tab')
    expect(opened.label).toBe(`${escaped}evil`)
    expect(opened.repoPath).toBe(path)
    const tab = mount(GcWorkspaceTab, { props: { tab: opened, current: true }, global: { plugins: [pinia] } })
    expect(tab.get('[data-ui="workspace-tab-member"]').text()).toContain(`${escaped}evil`)
    expect(tab.get('[data-ui="workspace-tab-member"]').text()).not.toContain('\u202e')
  })

  it('searches recent repositories by full path and opens the exact selected path', async () => {
    const { wrapper, store, workspace } = mountSwitchers()
    const load = vi.spyOn(store, 'loadRepository').mockResolvedValue({ status: 'ready' })
    await wrapper.get('[data-ui="repo.switch"]').trigger('click')
    expect(document.activeElement).toBe(popup().querySelector('input'))
    expect(popup().querySelectorAll('[data-repository-path]')).toHaveLength(2)
    await search('another')
    expect(popup().querySelectorAll('[data-repository-path]')).toHaveLength(1)
    popup().querySelector<HTMLButtonElement>('[data-repository-path]')!.click()
    await flushPromises()
    const opened = workspace.repositoryTabFor('/another/same name ')
    expect(opened).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/another/same name ', opened?.id)
    expect(document.querySelector('.repository-switch-menu')).toBeNull()
  })

  it('keeps current repository context and dismisses with Escape or an outside click', async () => {
    const { wrapper, store } = mountSwitchers()
    const load = vi.spyOn(store, 'loadRepository')
    await wrapper.get('[data-ui="repo.switch"]').trigger('click')
    popup().querySelector<HTMLButtonElement>('[data-repository-path="/repos/current"]')!.click()
    await flushPromises()
    expect(load).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="repo.switch"]').trigger('click')
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    expect(document.querySelector('.repository-switch-menu')).toBeNull()
    expect(document.activeElement).toBe(wrapper.get('[data-ui="repo.switch"]').element)
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await flushPromises()
    expect(document.querySelector('.repository-switch-menu')).toBeNull()
  })

  it('keeps the panel mounted when focus moves into a dialog opened on top of it', async () => {
    const { wrapper } = mountSwitchers()
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    const input = popup().querySelector('input')!
    expect(document.activeElement).toBe(input)
    const dialog = document.createElement('div')
    dialog.setAttribute('role', 'dialog')
    dialog.tabIndex = -1
    document.body.appendChild(dialog)
    dialog.focus()
    dialog.dispatchEvent(new FocusEvent('focusin', { bubbles: true }))
    await flushPromises()
    expect(document.querySelector('.repository-switch-menu')).not.toBeNull()
    expect(input.isConnected).toBe(true)
    document.body.removeChild(dialog)
  })

  it('returns focus to the switcher after the shortcuts dialog handles Escape', async () => {
    const { wrapper } = mountSwitchers()
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    const input = popup().querySelector('input')!
    expect(document.activeElement).toBe(input)
    const modal = mount(GcKeyboardShortcutsModal, { props: { open: false }, attachTo: document.body })
    await modal.setProps({ open: true })
    await flushPromises()
    const dialog = document.querySelector<HTMLElement>('.gc-modal[role="dialog"]')
    if (dialog === null) throw new Error('Expected shortcuts dialog')
    const focused = document.activeElement
    if (!(focused instanceof HTMLElement) || !dialog.contains(focused)) throw new Error('Expected focus in shortcuts dialog')
    expect(document.querySelector('.repository-switch-menu')).not.toBeNull()
    focused.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    expect(modal.emitted('close')).toHaveLength(1)
    await modal.setProps({ open: false })
    await flushPromises()
    expect(document.querySelector('.gc-modal')).toBeNull()
    expect(document.querySelector('.repository-switch-menu')).not.toBeNull()
    expect(document.activeElement).toBe(input)
  })

  it('offers the folder picker and preserves state on cancellation', async () => {
    const { wrapper, store } = mountSwitchers()
    const openRepository = vi.spyOn(commands, 'openRepository').mockResolvedValue({ status: 'ok', data: null })
    const load = vi.spyOn(store, 'loadRepository')
    await wrapper.get('[data-ui="repo.switch"]').trigger('click')
    popup().querySelector<HTMLButtonElement>('footer button')!.click()
    await flushPromises()
    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).not.toHaveBeenCalled()
  })

  it('navigates results with arrow keys and checks out the full local reference', async () => {
    const { wrapper, store, feature } = mountSwitchers()
    const checkout = vi.spyOn(store, 'checkoutBranch').mockResolvedValue(true)
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('feature')
    popup().querySelector('input')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    expect(document.activeElement).toBe(popup().querySelector('[data-branch-target]'))
    popup().querySelector<HTMLButtonElement>('[data-branch-target]')!.click()
    await flushPromises()
    expect(checkout).toHaveBeenCalledWith(feature.fullName)
    expect(wrapper.emitted('switched')).toHaveLength(1)
  })

  it('does not emit another tab branch SHA or close its switcher after checkout completes', async () => {
    const { wrapper, store, feature, workspace } = mountSwitchers()
    workspace.$patch({
      tabs: [
        { id: 'current-tab', kind: 'repository', repoPath: '/repos/current', label: 'current', available: true },
        { id: 'other-tab', kind: 'repository', repoPath: '/repos/other', label: 'other', available: true },
      ],
      activeTabId: 'current-tab',
    })
    let finishCheckout!: (result: boolean) => void
    vi.spyOn(store, 'checkoutBranch').mockImplementation(() => new Promise(resolve => { finishCheckout = resolve }))
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('feature')
    popup().querySelector<HTMLButtonElement>('[data-branch-target]')!.click()
    workspace.activeTabId = 'other-tab'
    store.branches = store.branches.map(branch => ({ ...branch, isHead: branch.name === feature.name, targetSha: 'other-tab-sha' }))

    finishCheckout(true)
    await flushPromises()

    expect(wrapper.emitted('switched')).toBeUndefined()
    expect(document.querySelector('.repository-switch-menu')).not.toBeNull()
  })

  it('opens the occupying worktree without issuing a checkout', async () => {
    const { wrapper, store, feature, workspace } = mountSwitchers()
    store.worktreeRows = [{ worktree: { path: '/linked worktree', branchName: feature.name, headOid: feature.targetSha, locked: false, lockReason: null, prunable: false }, state: null, error: null }]
    const worktreeState = vi.spyOn(commands, 'getWorktreeState').mockResolvedValue({
      status: 'ok',
      data: {
        worktree: { path: '/linked worktree', branchName: feature.name, headOid: feature.targetSha, locked: false, lockReason: null, prunable: false },
        isCurrent: false,
        status: { head: feature.name, headSha: feature.targetSha, detached: false, entries: [] },
      },
    })
    const load = vi.spyOn(store, 'loadRepository').mockResolvedValue({ status: 'ready' })
    const checkout = vi.spyOn(store, 'checkoutBranch')
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('feature')
    expect(popup().textContent).toContain(SWITCHER_COPY.openWorktree)
    popup().querySelector<HTMLButtonElement>('[data-branch-target]')!.click()
    await flushPromises()
    expect(worktreeState).toHaveBeenCalledWith('/repos/current', '/linked worktree')
    const opened = workspace.repositoryTabFor('/linked worktree')
    expect(opened).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/linked worktree', opened?.id)
    expect(checkout).not.toHaveBeenCalled()
  })

  it('surfaces the grant failure and never opens a tab when the linked worktree is refused', async () => {
    const { wrapper, store, feature, workspace, pinia } = mountSwitchers()
    store.worktreeRows = [{ worktree: { path: '/linked worktree', branchName: feature.name, headOid: feature.targetSha, locked: false, lockReason: null, prunable: false }, state: null, error: null }]
    vi.spyOn(commands, 'getWorktreeState').mockResolvedValue({ status: 'error', error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' } })
    const load = vi.spyOn(store, 'loadRepository')
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('feature')
    popup().querySelector<HTMLButtonElement>('[data-branch-target]')!.click()
    await flushPromises()
    expect(load).not.toHaveBeenCalled()
    expect(workspace.repositoryTabFor('/linked worktree')).toBeNull()
    expect(useMessagesStore(pinia).items.some(item => item.text.includes('not open in this session'))).toBe(true)
  })

  it('retains a refused checkout error and does not announce a switch', async () => {
    const { wrapper, store, pinia } = mountSwitchers()
    vi.spyOn(store, 'checkoutBranch').mockImplementation(async () => {
      store.branchCheckoutPending = true
      store.publishBranchCheckoutFailure(store.activeTabId, { code: 'git', message: 'Local changes would be overwritten' })
      store.branchCheckoutPending = false
      return false
    })
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('feature')
    popup().querySelector<HTMLButtonElement>('[data-branch-target]')!.click()
    await flushPromises()
    expect(useMessagesStore(pinia).items.filter(item => item.text === 'Local changes would be overwritten')).toHaveLength(1)
    expect(wrapper.emitted('switched')).toBeUndefined()
    expect(store.currentBranch?.name).toBe('main')
  })

  it('records a delayed checkout failure after Escape', async () => {
    const { wrapper, store, pinia } = mountSwitchers()
    let finish!: () => void
    vi.spyOn(store, 'checkoutBranch').mockImplementation(() => new Promise<boolean>(resolve => {
      store.branchCheckoutPending = true
      finish = () => {
        store.publishBranchCheckoutFailure(store.activeTabId, { code: 'git', message: 'Checkout refused' })
        store.branchCheckoutPending = false
        resolve(false)
      }
    }))
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('feature')
    popup().querySelector<HTMLButtonElement>('[data-branch-target]')!.click()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    finish()
    await flushPromises()
    expect(useMessagesStore(pinia).items.filter(item => item.text === 'Checkout refused')).toHaveLength(1)
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    expect(popup().querySelector('[role="alert"]')).toBeNull()
  })

  it('disables the branch switcher and its options while a checkout is pending', async () => {
    const { wrapper, store } = mountSwitchers()
    await wrapper.get('[data-ui="branch.switch"]').trigger('click')
    await search('absent branch')
    expect(popup().textContent).toContain(SWITCHER_COPY.noBranches)
    await search('')
    store.branchCheckoutPending = true
    await flushPromises()
    expect(wrapper.get('[data-ui="branch.switch"]').attributes('disabled')).toBeDefined()
    expect(popup().querySelectorAll('[data-switch-option]:not(:disabled)')).toHaveLength(0)
    expect(popup().textContent).toContain(SWITCHER_COPY.switching)
  })

  it('leaves the repository switcher enabled while a branch checkout is pending', async () => {
    const { wrapper, store } = mountSwitchers()
    store.branchCheckoutPending = true
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.switch"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="repo.switch"]').trigger('click')
    const options = popup().querySelectorAll('[data-switch-option]')
    expect(options.length).toBeGreaterThan(0)
    expect(popup().querySelectorAll('[data-switch-option]:disabled')).toHaveLength(0)
  })
})
