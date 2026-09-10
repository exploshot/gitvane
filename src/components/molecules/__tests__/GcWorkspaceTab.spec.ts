import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'

import GcWorkspaceTab from '@/components/molecules/GcWorkspaceTab.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import { REPOSITORY_TAB_KIND, REVIEW_TAB_KIND } from '@/constants/workspace'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectionHealth, RemoteConnectionRecord } from '@/stores/remoteConnections'
import type { RepositoryWorkspaceTab, ReviewWorkspaceTab } from '@/stores/workspace'

const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'
const HOST = 'box-96core'

const LOCAL_TAB: RepositoryWorkspaceTab = { id: 'tab-1', kind: REPOSITORY_TAB_KIND, repoPath: '/home/ada/project', label: 'project', available: true }
const REMOTE_TAB: RepositoryWorkspaceTab = { id: 'tab-2', kind: REPOSITORY_TAB_KIND, repoPath: ENDPOINT, label: 'grant_12345678901', available: true }
const REVIEW_TAB: ReviewWorkspaceTab = {
  id: 'tab-3', kind: REVIEW_TAB_KIND, repoPath: null, label: 'PR #1', available: true,
  review: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'org/repo', number: 1 },
}

function record(health: RemoteConnectionHealth): RemoteConnectionRecord {
  return {
    endpoint: ENDPOINT, host: HOST, user: null, port: 22, path: '/home/ada/project', label: 'gitvane',
    sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', health,
  }
}

enableAutoUnmount(afterEach)

function mountTab(tab: RepositoryWorkspaceTab | ReviewWorkspaceTab, health?: RemoteConnectionHealth) {
  const pinia = createPinia()
  const connections = useRemoteConnectionsStore(pinia)
  if (health !== undefined) connections.$patch({ connections: { [ENDPOINT]: record(health) } })
  return mount(GcWorkspaceTab, { props: { tab, current: false }, global: { plugins: [pinia] } })
}

const LOCAL_PILL_SELECTOR = '[data-ui="workspace-tab-local"]'
const HEALTH_PILL_SELECTOR = '[data-ui="workspace-tab-health"]'
const HOST_CHIP_SELECTOR = '[data-ui="remote-host-chip"]'
const AGENT_BADGE_SELECTOR = '[data-ui="agent-count-badge"]'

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

  it('never renders a reconnecting label on the tab pill - no such backend state exists', () => {
    const wrapper = mountTab(REMOTE_TAB, { status: 'disconnected', reason: 'transportLost' })
    expect(wrapper.text().toLowerCase()).not.toContain('reconnecting')
  })

  it('renders no status affordances at all for a review tab', () => {
    const wrapper = mountTab(REVIEW_TAB)
    expect(wrapper.find('[data-ui="workspace-tab-status"]').exists()).toBe(false)
  })

  it('hides the agent-count badge while no agent-count IPC exists, and would show it once a positive count is wired', () => {
    const wrapper = mountTab(LOCAL_TAB)
    expect(wrapper.find(AGENT_BADGE_SELECTOR).exists()).toBe(false)
  })

  it('keeps exactly one decorative icon inside the tab member button regardless of the added status block', () => {
    const wrapper = mountTab(REMOTE_TAB, { status: 'connected' })
    expect(wrapper.get('[data-ui="workspace-tab-member"]').findAll('svg')).toHaveLength(1)
  })
})
