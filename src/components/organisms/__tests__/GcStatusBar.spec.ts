import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import type { App } from 'vue'

import { queryHostPlatform } from '@/api/hostPlatform'
import GcWindowResizeHandles from '@/components/atoms/GcWindowResizeHandles.vue'
import { provideHostPlatform } from '@/composables/usePlatform'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBackgroundTasks from '@/components/organisms/GcBackgroundTasks.vue'
import GcMessages from '@/components/organisms/GcMessages.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcStatusBar from '@/components/organisms/GcStatusBar.vue'
import { SHELL_COPY } from '@/constants/copy'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { keyboardShortcutChord, KEYBOARD_SHORTCUTS_COPY, OPEN_SHORTCUTS_MODAL_SHORTCUT } from '@/constants/keyboardShortcuts'
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_REVEAL_MS } from '@/constants/backgroundTasks'
import { PROFILE_WRITER_COPY } from '@/constants/profileWriter'
import { SETTINGS_COPY } from '@/constants/settings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useProfileWriterStore } from '@/stores/profileWriter'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import { commands } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks() })

describe('GcStatusBar', () => {
  it.each([
    ['linux', 'Ctrl'],
    ['macos', '⌘'],
  ] as const)('shows the %s IPC platform shortcut label and chrome despite a Macintosh user agent', async (platform, modifier) => {
    vi.spyOn(commands, 'getHostPlatform').mockResolvedValue({ status: 'ok', data: platform })
    vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Mozilla/5.0 (Macintosh; Intel Mac OS X)')
    const previousUserAgentData = Object.getOwnPropertyDescriptor(navigator, 'userAgentData')
    Object.defineProperty(navigator, 'userAgentData', { value: { platform: 'macOS' }, configurable: true })
    try {
      const hostPlatform = await queryHostPlatform()
      const platformPlugin = { install(app: App) { provideHostPlatform(app, hostPlatform) } }
      const wrapper = mount(GcStatusBar, { global: { plugins: [createPinia(), platformPlugin] } })
      const chrome = mount(GcWindowResizeHandles, { global: { plugins: [platformPlugin] } })
      expect(commands.getHostPlatform).toHaveBeenCalledTimes(1)
      expect(wrapper.get('[data-ui="status-bar.shortcuts"]').text()).toBe(`${modifier}/ ${KEYBOARD_SHORTCUTS_COPY.footerButtonLabel}`)
      expect(chrome.find('.window-resize').exists()).toBe(platform === 'linux')
    } finally {
      if (previousUserAgentData === undefined) Reflect.deleteProperty(navigator, 'userAgentData')
      else Object.defineProperty(navigator, 'userAgentData', previousUserAgentData)
    }
  })

  it('renders repository state and encoding without an agent counter', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    useShellStore(pinia).activeView = 'repository'
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.get('.truncate').text()).toBe(SHELL_COPY.noRepository)
    expect(wrapper.get('footer').element.children).toHaveLength(6)
    expect(wrapper.get('footer > :nth-last-child(2)').text()).toBe(SHELL_COPY.encoding)
    expect(wrapper.get('footer > :last-child').text()).toBe(
      `${keyboardShortcutChord(OPEN_SHORTCUTS_MODAL_SHORTCUT, false).join('')} ${KEYBOARD_SHORTCUTS_COPY.footerButtonLabel}`,
    )

    repository.$patch({
      loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] },
    })
    await nextTick()

    expect(wrapper.getComponent(GcBranchChip).text()).toBe('main')
    expect(wrapper.getComponent(GcAheadBehind).text()).toBe(SHELL_COPY.clean)
    expect(wrapper.get('footer > :nth-last-child(2)').text()).toBe(SHELL_COPY.encoding)
    expect(wrapper.get('footer').element.children).toHaveLength(7)
  })

  it('shows an unavailable branch label when the session is lost with cached detached status', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    useShellStore(pinia).activeView = 'repository'
    repository.$patch({
      loadState: 'ready',
      status: { head: null, headSha: null, detached: true, entries: [] },
    })
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.text()).toContain(SHELL_COPY.detached)

    repository.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    await nextTick()

    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain(SHELL_COPY.detached)
  })

  it('hides cached branch data when refresh reports an unavailable repository', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    useShellStore(pinia).activeView = 'repository'
    repository.$patch({
      loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] },
      refreshError: { code: 'repository_path_unavailable', message: 'Repository missing' },
    })
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.repositoryUnavailable)
    expect(wrapper.findComponent(GcBranchChip).exists()).toBe(false)
  })

  it('opens the keyboard shortcuts modal from the footer button', async () => {
    const pinia = createPinia()
    const shell = useShellStore(pinia)
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(shell.shortcutsModalOpen).toBe(false)
    await wrapper.get('[data-ui="status-bar.shortcuts"]').trigger('click')
    expect(shell.shortcutsModalOpen).toBe(true)
  })

  it('journals a degraded session with a recovery action', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    const messages = useMessagesStore(pinia)
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    settings.reportSessionError('restore')
    await nextTick()

    expect(messages.items.at(-1)?.text).toBe(SETTINGS_COPY.sessionRestoreFailed)
    expect(messages.items.at(-1)?.action?.label).toBe(SETTINGS_COPY.retrySession)
    expect(wrapper.text()).not.toContain(SETTINGS_COPY.sessionRestoreFailed)

    settings.clearSessionError('restore')
    await nextTick()
  })

  it('updates one message when session persistence fails again', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    const messages = useMessagesStore(pinia)
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    settings.reportSessionError('restore')
    settings.reportSessionError('restore')
    await nextTick()
    expect(messages.items.filter(item => item.text === SETTINGS_COPY.sessionRestoreFailed)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(SETTINGS_COPY.sessionRestoreFailed)
  })
})

it('opens message history from the footer and clears its unread severity badge', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] }, attachTo: document.body })
  expect(wrapper.findComponent(GcMessages).exists()).toBe(true)
  messages.add({ key: 'failure', severity: 'error', source: 'Repository', text: 'Could not refresh' })
  messages.add({ key: 'warning', severity: 'warning', source: 'Branches', text: 'Retry suggested' })
  messages.add({ key: 'info', severity: 'info', source: 'Workspace', text: 'Sync pending' })
  await nextTick()
  expect(wrapper.findAll('[data-ui="messages.badge"]').map(badge => badge.text())).toEqual(['1', '1', '1'])
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  expect([...document.body.querySelectorAll('[data-ui="messages.text"]')].map(item => item.textContent))
    .toEqual(['Sync pending', 'Retry suggested', 'Could not refresh'])
  expect(messages.unread.error).toBe(0)
  expect(messages.unread.warning).toBe(0)
  expect(messages.unread.info).toBe(0)
  expect(wrapper.find('[data-ui="messages.badge"]').exists()).toBe(false)
})


it('shows indexing progress for any repository through the footer background-task indicator', async () => {
  vi.useFakeTimers()
  const pinia = createPinia()
  const tasks = useBackgroundTasksStore(pinia)
  useShellStore(pinia).activeView = 'repository'
  const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] }, attachTo: document.body })
  expect(wrapper.findComponent(GcBackgroundTasks).exists()).toBe(true)
  expect(wrapper.find('[data-ui="background-tasks.trigger"]').exists()).toBe(false)
  const id = tasks.begin({ kind: 'indexing', repoPath: '/other' })
  tasks.setPhase(id, 'running')
  tasks.report(id, 250, 1000)
  await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
  expect(wrapper.get('[data-ui="background-tasks.label"]').text()).toBe(BACKGROUND_TASK_COPY.label('indexing', null))
  await wrapper.get('[data-ui="background-tasks.trigger"]').trigger('click')
  await nextTick()
  const bar = document.body.querySelector('[data-ui="background-tasks.progress"]')
  expect(bar?.getAttribute('aria-valuenow')).toBe('25')
  expect(document.body.querySelector('[data-ui="background-tasks.count"]')?.textContent).toBe('250 / 1,000')
  tasks.settle(id)
  await nextTick()
  expect(document.body.querySelector('[data-ui="background-tasks.progress"]')).toBeNull()
  vi.useRealTimers()
})

it('shows the profile writer badge in the footer once the state is known', async () => {
  const pinia = createPinia()
  const profileWriter = useProfileWriterStore(pinia)
  useShellStore(pinia).activeView = 'repository'
  const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })
  expect(wrapper.find('[data-ui="profile-writer.badge"]').exists()).toBe(false)
  profileWriter.state = { kind: 'daemonPeer' }
  await nextTick()
  const badges = wrapper.findAll('[data-ui="profile-writer.badge"]')
  expect(badges).toHaveLength(1)
  expect(badges[0].text()).toBe(PROFILE_WRITER_COPY.badgeLabel({ kind: 'daemonPeer' }))
  expect(badges[0].attributes('data-state')).toBe('daemonPeer')
})
