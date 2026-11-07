import { graphData } from '@/tests/support/graphData'
import { enableAutoUnmount, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useRepositoryStore } from '@/stores/repository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useMessagesStore } from '@/stores/messages'
import type { RemoteConnectionRecord } from '@/stores/remoteConnections'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const commands = vi.hoisted(() => ({
  cherryPickInProgress: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(),
  listWorktrees: vi.fn(), previewDestructiveOperation: vi.fn(), resetBranch: vi.fn(), revertCommit: vi.fn(),
  applyHistoryEdit: vi.fn(), createBranch: vi.fn(), createTag: vi.fn(), getCommitIdentity: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/types/generated/bindings')>(), commands,
}))

const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'
// see NGG-244/NGG-21: a non-null, non-searched repoPath renders through
// GcIndexedCommitGraph (GcCommitGraphPanel.vue's v-if branch), not
// GcCommitGraphList - that branch is only for an active search query.
const LIST_NAME = 'GcIndexedCommitGraph'

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
})

function connectedRecord(): RemoteConnectionRecord {
  return {
    endpoint: ENDPOINT, host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane',
    sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available',
    stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
  }
}

function mountView() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const repository = useRepositoryStore(pinia)
  const connections = useRemoteConnectionsStore(pinia)
  const wrapper = shallowMount(GcRepositoryView, { global: { plugins: [pinia], renderStubDefaultSlot: true,
    stubs: { GcCommitGraphPanel: false, GcCommitGraphList: true, GcIndexedCommitGraph: true } } })
  return { repository, connections, wrapper }
}

describe('a terminal remote disconnect keeps already-rendered commit graph data', () => {
  it('retains every already-rendered row and publishes a recovery message after a transport-lost disconnect', async () => {
    const { repository, connections, wrapper } = mountView()
    connections.$patch({ connections: { [ENDPOINT]: connectedRecord() } })
    const seededCommits = [childCommit, rootCommit]
    expect(seededCommits.length).toBeGreaterThan(0)
    repository.$patch({ repoPath: ENDPOINT, commitGraph: seededCommits, commitGraphLayout: graphData(seededCommits).layout, loadState: 'ready' })
    await wrapper.vm.$nextTick()

    expect(wrapper.get('[data-ui="repo.workspace"]').element).toBeInstanceOf(Element)
    expect(wrapper.getComponent(GcCommitGraphPanel).element).toBeInstanceOf(Element)
    const before = wrapper.getComponent({ name: LIST_NAME }).props('commits')
    expect(before).toHaveLength(seededCommits.length)

    connections.applyEvent({
      schemaVersion: 1, endpoint: ENDPOINT, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      event: { type: 'disconnected', reason: 'transportLost', cause: null },
    })
    await wrapper.vm.$nextTick()

    const after = wrapper.getComponent({ name: LIST_NAME }).props('commits')
    expect(after).toHaveLength(seededCommits.length)
    expect(after.length).toBeGreaterThan(0)
    expect(after).toEqual(before)

    const recovery = useMessagesStore().items.filter(item => item.identity.kind === 'remote-disconnect')
    expect(recovery).toHaveLength(1)
    expect(recovery[0]?.action).toBeDefined()
    expect(wrapper.findComponent({ name: 'GcRemoteConnectionBanner' }).exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connection.connect-again"]').exists()).toBe(false)
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(wrapper.find('[aria-modal]').exists()).toBe(false)
  })
})
