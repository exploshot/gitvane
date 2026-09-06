import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcStatusBar from '@/components/organisms/GcStatusBar.vue'
import { SHELL_COPY } from '@/constants/copy'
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
    const wrapper = mount(GcStatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.get('.truncate').text()).toBe(SHELL_COPY.noRepository)
    expect(wrapper.get('footer').element.children).toHaveLength(2)
    expect(wrapper.get('.ml-auto').text()).toBe(SHELL_COPY.encoding)

    repository.$patch({
      loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] },
    })
    await nextTick()

    expect(wrapper.getComponent(GcBranchChip).text()).toBe('main')
    expect(wrapper.getComponent(GcAheadBehind).text()).toBe(SHELL_COPY.clean)
    expect(wrapper.get('.ml-auto').text()).toBe(SHELL_COPY.encoding)
    expect(wrapper.get('footer').element.children).toHaveLength(3)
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
