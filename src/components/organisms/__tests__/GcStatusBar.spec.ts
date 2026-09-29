import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcStatusBar from '@/components/organisms/GcStatusBar.vue'
import { SHELL_COPY } from '@/constants/copy'
import { keyboardShortcutChord, KEYBOARD_SHORTCUTS_COPY, OPEN_SHORTCUTS_MODAL_SHORTCUT } from '@/constants/keyboardShortcuts'
import { useHistoryProgressStore } from '@/stores/historyProgress'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'

const SESSION_NOTICE_SELECTOR = '[data-ui="session-degraded-notice"]'
const SESSION_ACTION_SELECTOR = '[data-ui="session-degraded-action"]'
const SESSION_DISMISS_SELECTOR = '[data-ui="session-degraded-dismiss"]'
const DEGRADED_MESSAGE = 'Could not read the saved workspace session. bridge closed'

enableAutoUnmount(afterEach)

describe('GcStatusBar', () => {
  it('renders repository state and encoding without an agent counter', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    useShellStore(pinia).activeView = 'repository'
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.get('.truncate').text()).toBe(SHELL_COPY.noRepository)
    expect(wrapper.get('footer').element.children).toHaveLength(4)
    expect(wrapper.get('footer > :nth-last-child(2)').text()).toBe(SHELL_COPY.encoding)
    expect(wrapper.get('footer > :last-child').text()).toBe(
      `${keyboardShortcutChord(OPEN_SHORTCUTS_MODAL_SHORTCUT, true).join('')} ${KEYBOARD_SHORTCUTS_COPY.footerButtonLabel}`,
    )

    repository.$patch({
      loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] },
    })
    await nextTick()

    expect(wrapper.getComponent(GcBranchChip).text()).toBe('main')
    expect(wrapper.getComponent(GcAheadBehind).text()).toBe(SHELL_COPY.clean)
    expect(wrapper.get('footer > :nth-last-child(2)').text()).toBe(SHELL_COPY.encoding)
    expect(wrapper.get('footer').element.children).toHaveLength(5)
  })

  it('opens the keyboard shortcuts modal from the footer button', async () => {
    const pinia = createPinia()
    const shell = useShellStore(pinia)
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(shell.shortcutsModalOpen).toBe(false)
    await wrapper.get('[data-ui="status-bar.shortcuts"]').trigger('click')
    expect(shell.shortcutsModalOpen).toBe(true)
  })

  it('surfaces a degraded session indicator shell-wide and clears it once persistence recovers', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    const shell = useShellStore(pinia)
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.find(SESSION_NOTICE_SELECTOR).exists()).toBe(false)

    settings.reportSessionError(DEGRADED_MESSAGE)
    await nextTick()

    const notice = wrapper.get(SESSION_NOTICE_SELECTOR)
    expect(notice.text()).toContain(SHELL_COPY.sessionDegraded)

    expect(shell.activeView).not.toBe('settings')
    await notice.get(SESSION_ACTION_SELECTOR).trigger('click')
    expect(shell.activeView).toBe('settings')

    settings.clearSessionError()
    await nextTick()
    expect(wrapper.find(SESSION_NOTICE_SELECTOR).exists()).toBe(false)
  })

  it('dismisses the degraded session indicator independently of the action control', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    settings.reportSessionError(DEGRADED_MESSAGE)
    await nextTick()
    expect(wrapper.find(SESSION_NOTICE_SELECTOR).exists()).toBe(true)

    await wrapper.get(SESSION_DISMISS_SELECTOR).trigger('click')
    await nextTick()

    expect(wrapper.find(SESSION_NOTICE_SELECTOR).exists()).toBe(false)
    expect(settings.sessionError).toBeNull()
  })
})


it('shows active repository indexing percentage in the footer with an accessible tooltip', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  const progress = useHistoryProgressStore(pinia)
  const owner = Symbol('fixture')
  repository.repoPath = '/repo'
  shell.activeView = 'repository'
  progress.claim('/repo', owner)
  progress.update('/repo', owner, 250, 1000, false)
  const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })
  const bar = wrapper.get('[role="progressbar"]')
  expect(bar.text()).toContain('25%')
  expect(bar.attributes('aria-valuenow')).toBe('25')
  expect(wrapper.getComponent(GcTooltip).props('text')).toContain('250 / 1,000')
  progress.update('/repo', owner, 1000, 1000, true)
  await nextTick()
  expect(wrapper.find('[role="progressbar"]').exists()).toBe(false)
})

it('uses indeterminate progress before the total is known and hides inactive repository progress', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  const progress = useHistoryProgressStore(pinia)
  const owner = Symbol('fixture')
  repository.repoPath = '/repo'
  shell.activeView = 'repository'
  progress.claim('/repo', owner)
  const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })
  expect(wrapper.get('[role="progressbar"]').attributes('aria-valuenow')).toBeUndefined()
  expect(wrapper.get('[role="progressbar"]').text()).not.toContain('%')
  repository.repoPath = '/other'
  await nextTick()
  expect(wrapper.find('[role="progressbar"]').exists()).toBe(false)
  repository.repoPath = '/repo'
  progress.fail('/repo', owner)
  await nextTick()
  expect(wrapper.find('[role="progressbar"]').exists()).toBe(false)
})
