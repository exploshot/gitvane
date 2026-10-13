import { graphData } from '@/tests/support/graphData'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { computed, defineComponent } from 'vue'

import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcRemoteConnectionBanner from '@/components/organisms/GcRemoteConnectionBanner.vue'
import { childCommit, FIXTURE_NOW_MS, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useRepositoryStore } from '@/stores/repository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectionRecord } from '@/stores/remoteConnections'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(),
  listWorktrees: vi.fn(), previewDestructiveOperation: vi.fn(), resetBranch: vi.fn(), revertCommit: vi.fn(),
  applyHistoryEdit: vi.fn(), createBranch: vi.fn(), createTag: vi.fn(), getCommitIdentity: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'
// see NGG-244/NGG-21: a non-null, non-searched repoPath renders through
// GcIndexedCommitGraph (GcCommitGraphPanel.vue's v-if branch), not
// GcCommitGraphList - that branch is only for an active search query.
const LIST_NAME = 'GcIndexedCommitGraph'
const BANNER_SELECTOR = '[data-ui="remote-connection.banner"]'

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
})

function connectedRecord(): RemoteConnectionRecord {
  return {
    endpoint: ENDPOINT, host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane',
    sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available',
    health: { status: 'connected' },
  }
}

const Harness = defineComponent({
  components: { GcCommitGraphPanel, GcRemoteConnectionBanner },
  setup() {
    const repository = useRepositoryStore()
    return { repoPath: computed(() => repository.repoPath), now: FIXTURE_NOW_MS }
  },
  template: '<div><GcRemoteConnectionBanner :repo-path="repoPath" /><GcCommitGraphPanel :now="now" /></div>',
})

function mountHarness() {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const connections = useRemoteConnectionsStore(pinia)
  const wrapper = mount(Harness, { global: { plugins: [pinia], stubs: { GcCommitGraphList: true, GcIndexedCommitGraph: true } } })
  return { repository, connections, wrapper }
}

describe('a terminal remote disconnect keeps already-rendered commit graph data', () => {
  it('retains every already-rendered row and shows a non-blocking banner after a transport-lost disconnect', async () => {
    const { repository, connections, wrapper } = mountHarness()
    connections.$patch({ connections: { [ENDPOINT]: connectedRecord() } })
    const seededCommits = [childCommit, rootCommit]
    expect(seededCommits.length).toBeGreaterThan(0)
    repository.$patch({ repoPath: ENDPOINT, commitGraph: seededCommits, commitGraphLayout: graphData(seededCommits).layout, loadState: 'ready' })
    await wrapper.vm.$nextTick()

    const before = wrapper.getComponent({ name: LIST_NAME }).props('commits')
    expect(before).toHaveLength(seededCommits.length)
    expect(wrapper.find(BANNER_SELECTOR).exists()).toBe(false)

    connections.applyEvent({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      event: { type: 'disconnected', reason: 'transportLost', cause: null },
    })
    await wrapper.vm.$nextTick()

    const after = wrapper.getComponent({ name: LIST_NAME }).props('commits')
    expect(after).toHaveLength(seededCommits.length)
    expect(after.length).toBeGreaterThan(0)
    expect(after).toEqual(before)

    const banner = wrapper.get(BANNER_SELECTOR)
    expect(banner.attributes('role')).toBe('status')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(wrapper.find('[aria-modal]').exists()).toBe(false)
  })
})
