import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcAgentCountBadge from '@/components/atoms/GcAgentCountBadge.vue'
import GcWorkspaceTab from '@/components/molecules/GcWorkspaceTab.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import {
  REPOSITORY_TAB_KIND,
  REVIEW_TAB_KIND,
  TAB_MOVE_LEFT_DELTA,
  TAB_MOVE_RIGHT_DELTA,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_MIN_WIDTH_CLASS,
} from '@/constants/workspace'
import { PRIMARY_POINTER_BUTTON } from '@/constants/windowChrome'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectionHealth, RemoteConnectionRecord } from '@/stores/remoteConnections'
import type { RepositoryWorkspaceTab, ReviewWorkspaceTab } from '@/stores/workspace'

const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'
const HOST = 'box-96core'

const LOCAL_TAB: RepositoryWorkspaceTab = { id: 'tab-1', kind: REPOSITORY_TAB_KIND, repoPath: '/home/ada/project', label: 'project', available: true }
const REMOTE_TAB: RepositoryWorkspaceTab = { id: 'tab-2', kind: REPOSITORY_TAB_KIND, repoPath: ENDPOINT, label: 'grant_12345678901', available: true }
const REVIEW_TAB: ReviewWorkspaceTab = {
  id: 'tab-3', kind: REVIEW_TAB_KIND, reviewSource: 'provider', repoPath: null, localReview: null,
  label: 'PR #1', available: true,
  review: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'org/repo', number: 1 },
}

function record(health: RemoteConnectionHealth): RemoteConnectionRecord {
  return {
    endpoint: ENDPOINT, host: HOST, user: null, port: 22, path: '/home/ada/project', label: 'gitvane',
    sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', health,
  }
}

enableAutoUnmount(afterEach)

function mountTab(
  tab: RepositoryWorkspaceTab | ReviewWorkspaceTab,
  health?: RemoteConnectionHealth,
  extraProps: Record<string, unknown> = {},
) {
  const pinia = createPinia()
  const connections = useRemoteConnectionsStore(pinia)
  if (health !== undefined) connections.$patch({ connections: { [ENDPOINT]: record(health) } })
  return mount(GcWorkspaceTab, { props: { tab, current: false, ...extraProps }, global: { plugins: [pinia] } })
}

const LOCAL_PILL_SELECTOR = '[data-ui="workspace-tab-local"]'
const HEALTH_PILL_SELECTOR = '[data-ui="workspace-tab-health"]'
const HOST_CHIP_SELECTOR = '[data-ui="remote-host-chip"]'
const AGENT_BADGE_SELECTOR = '[data-ui="agent-count-badge"]'
const ROOT_SELECTOR = '[data-ui="workspace-tab"]'
const MEMBER_SELECTOR = '[data-ui="workspace-tab-member"]'
const CLOSE_SELECTOR = '[data-ui="workspace-tab-close"]'

function pointerdown(element: Element, button: number, clientX = 0, clientY = 0): void {
  element.dispatchEvent(new MouseEvent('pointerdown', { button, clientX, clientY, bubbles: true, cancelable: true }))
}

describe('GcWorkspaceTab host and health presentation', () => {
  it('shows a Local pill and no host chip or health pill for a local repository tab', () => {
    const wrapper = mountTab(LOCAL_TAB)
    expect(wrapper.get(LOCAL_PILL_SELECTOR).text()).toBe(REPOSITORY_COPY.local)
    expect(wrapper.find(HOST_CHIP_SELECTOR).exists()).toBe(false)
    expect(wrapper.find(HEALTH_PILL_SELECTOR).exists()).toBe(false)
  })

  it('shows a remote host chip and a Connected health pill for a connected remote tab', () => {
    const wrapper = mountTab(REMOTE_TAB, { status: 'connected' })
    expect(wrapper.get(HOST_CHIP_SELECTOR).text()).toBe(HOST)
    expect(wrapper.get(HEALTH_PILL_SELECTOR).text()).toBe('Connected')
    expect(wrapper.find(LOCAL_PILL_SELECTOR).exists()).toBe(false)
  })

  it('shows Syncing for an invalidated remote tab and Disconnected for a terminal disconnect', () => {
    expect(mountTab(REMOTE_TAB, { status: 'invalidated', kind: 'changed' }).get(HEALTH_PILL_SELECTOR).text()).toBe('Syncing')
    expect(mountTab(REMOTE_TAB, { status: 'disconnected', reason: 'transportLost' }).get(HEALTH_PILL_SELECTOR).text()).toBe('Disconnected')
    expect(mountTab(REMOTE_TAB, { status: 'disconnected', reason: 'requested' }).get(HEALTH_PILL_SELECTOR).text()).toBe('Disconnected')
  })

  it('renders no status affordances at all for a review tab', () => {
    const wrapper = mountTab(REVIEW_TAB)
    expect(wrapper.find('[data-ui="workspace-tab-status"]').exists()).toBe(false)
  })

  it('hides the agent-count badge on the tab while no agent-count IPC exists', () => {
    const wrapper = mountTab(LOCAL_TAB)
    expect(wrapper.find(AGENT_BADGE_SELECTOR).exists()).toBe(false)
  })

  it('GcAgentCountBadge itself renders once a positive count is passed in', () => {
    const badge = mount(GcAgentCountBadge, { props: { count: 3 } })
    expect(badge.get(AGENT_BADGE_SELECTOR).text()).toContain('3')
  })

  it('keeps exactly one decorative icon inside the tab member button regardless of the added status block', () => {
    const wrapper = mountTab(REMOTE_TAB, { status: 'connected' })
    expect(wrapper.get('[data-ui="workspace-tab-member"]').findAll('svg')).toHaveLength(1)
  })

  it('reserves enough width for the title alongside the fixed-width status pill and close button', () => {
    const wrapper = mountTab(LOCAL_TAB)
    expect(wrapper.get(ROOT_SELECTOR).classes()).toContain(WORKSPACE_TAB_MIN_WIDTH_CLASS)
    expect(WORKSPACE_TAB_MIN_WIDTH_CLASS).not.toBe('min-w-gc-96')
    expect(wrapper.get(MEMBER_SELECTOR).classes()).toContain('min-w-0')
    expect(wrapper.get('[data-ui="workspace-tab-status"]').classes()).toContain('shrink-0')
  })
})

describe('GcWorkspaceTab catalog label presentation', () => {
  it('prefers catalog record label reactively over grant tab label while keeping endpoint identity unchanged', async () => {
    const pinia = createPinia()
    const connections = useRemoteConnectionsStore(pinia)
    connections.$patch({ connections: { [ENDPOINT]: { ...record({ status: 'connected' }), label: 'Worker QA' } } })
    const wrapper = mount(GcWorkspaceTab, { props: { tab: REMOTE_TAB, current: false }, global: { plugins: [pinia] } })

    const member = wrapper.get(MEMBER_SELECTOR)
    expect(member.text()).toBe('Worker QA')
    expect(member.text()).not.toContain(REMOTE_TAB.label)
    expect(wrapper.get(CLOSE_SELECTOR).attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.closeTabLabel('Worker QA'))
    expect(wrapper.get(ROOT_SELECTOR).attributes('data-tab-id')).toBe(REMOTE_TAB.id)
    expect(member.attributes('data-member-id')).toBe(REMOTE_TAB.id)
    expect(wrapper.props('tab')).toMatchObject({ repoPath: ENDPOINT })
    await member.trigger('click')
    expect(wrapper.emitted('select')).toEqual([[]])

    connections.connections[ENDPOINT]!.label = 'Worker QA Renamed'
    await nextTick()
    expect(wrapper.get(MEMBER_SELECTOR).text()).toBe('Worker QA Renamed')
    expect(wrapper.get(CLOSE_SELECTOR).attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.closeTabLabel('Worker QA Renamed'))
    expect(wrapper.get(ROOT_SELECTOR).attributes('data-tab-id')).toBe(REMOTE_TAB.id)
  })

  it('falls back to tab label when catalog record is unavailable', () => {
    const wrapper = mountTab(REMOTE_TAB)
    expect(wrapper.get(MEMBER_SELECTOR).text()).toBe(REMOTE_TAB.label)
    expect(wrapper.get(CLOSE_SELECTOR).attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.closeTabLabel(REMOTE_TAB.label))
  })

  it('retains local and review tab labels without consulting remote catalog', () => {
    const localWrapper = mountTab(LOCAL_TAB)
    expect(localWrapper.get(MEMBER_SELECTOR).text()).toBe(LOCAL_TAB.label)
    expect(localWrapper.get(CLOSE_SELECTOR).attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.closeTabLabel(LOCAL_TAB.label))

    const reviewWrapper = mountTab(REVIEW_TAB)
    expect(reviewWrapper.get(MEMBER_SELECTOR).text()).toBe(REVIEW_TAB.label)
    expect(reviewWrapper.get(CLOSE_SELECTOR).attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.closeTabLabel(REVIEW_TAB.label))
  })
})

describe('GcWorkspaceTab reorder affordances', () => {
  it('emits move with the left delta on Alt+ArrowLeft and the right delta on Alt+ArrowRight', async () => {
    const wrapper = mountTab(LOCAL_TAB)
    await wrapper.get(MEMBER_SELECTOR).trigger('keydown', { key: 'ArrowLeft', altKey: true })
    await wrapper.get(MEMBER_SELECTOR).trigger('keydown', { key: 'ArrowRight', altKey: true })

    expect(wrapper.emitted('move')?.[0]).toEqual([TAB_MOVE_LEFT_DELTA])
    expect(wrapper.emitted('move')?.[1]).toEqual([TAB_MOVE_RIGHT_DELTA])
  })

  it('ignores ArrowLeft/ArrowRight without the Alt modifier', async () => {
    const wrapper = mountTab(LOCAL_TAB)
    await wrapper.get(MEMBER_SELECTOR).trigger('keydown', { key: 'ArrowLeft' })
    await wrapper.get(MEMBER_SELECTOR).trigger('keydown', { key: 'ArrowRight' })

    expect(wrapper.emitted('move')).toBeUndefined()
  })

  it('emits dragstart on a primary-button pointerdown over the tab body', () => {
    const wrapper = mountTab(LOCAL_TAB)
    pointerdown(wrapper.get(ROOT_SELECTOR).element, PRIMARY_POINTER_BUTTON, 10, 4)

    expect(wrapper.emitted('dragstart')).toHaveLength(1)
  })

  it('does not emit dragstart for a non-primary pointer button', () => {
    const wrapper = mountTab(LOCAL_TAB)
    pointerdown(wrapper.get(ROOT_SELECTOR).element, 2, 10, 4)

    expect(wrapper.emitted('dragstart')).toBeUndefined()
  })

  it('does not emit dragstart when the pointerdown originates on the close button', () => {
    const wrapper = mountTab(LOCAL_TAB)
    pointerdown(wrapper.get(CLOSE_SELECTOR).element, PRIMARY_POINTER_BUTTON)

    expect(wrapper.emitted('dragstart')).toBeUndefined()
  })

  it('still emits close and select on their own triggers while dragging affordances are present', async () => {
    const wrapper = mountTab(LOCAL_TAB)
    await wrapper.get(CLOSE_SELECTOR).trigger('click')
    await wrapper.get(MEMBER_SELECTOR).trigger('click')

    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(wrapper.emitted('select')).toHaveLength(1)
  })

  it('applies the dragging classes and a translateX transform sourced from dragOffsetX', () => {
    const wrapper = mountTab(LOCAL_TAB, undefined, { dragging: true, dragOffsetX: 42 })
    const root = wrapper.get(ROOT_SELECTOR)

    expect(root.classes()).toContain('cursor-grabbing')
    expect(root.attributes('style')).toContain('translateX(42px)')
  })

  it('renders no transform when not dragging', () => {
    const wrapper = mountTab(LOCAL_TAB)
    expect(wrapper.get(ROOT_SELECTOR).attributes('style')).toBeUndefined()
  })
})
