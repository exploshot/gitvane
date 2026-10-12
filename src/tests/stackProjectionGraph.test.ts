import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { useStacksStore } from '@/stores/stacks'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { diamondStackFixture } from '@/tests/support/stackFixtures'
import type { StackProviderProjection } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ getStackProviderProjection: vi.fn() }))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})
enableAutoUnmount(afterEach)
const repoPath = '/qa/projection'
const stack = diamondStackFixture()
function projection(nativeChildByBranch: StackProviderProjection['nativeChildByBranch']) {
  return { status: 'ok' as const, data: {
    stackId: stack.id, nativeChildByBranch, nativeChains: [], baseChains: [],
    changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
  } satisfies StackProviderProjection }
}
function setup() {
  const store = useStacksStore()
  useRepositoryStore().$patch({ repoPath, loadState: 'ready' })
  store.repoState(repoPath).stacks = [structuredClone(stack)]
  store.selectStack(repoPath, stack.id)
  store.repoState(repoPath).loadState = 'ready'
  vi.spyOn(store, 'load').mockResolvedValue(undefined)
  vi.spyOn(store, 'reload').mockResolvedValue(undefined)
  vi.spyOn(store, 'loadRecoveries').mockResolvedValue(undefined)
  vi.spyOn(store, 'loadRestorePoints').mockResolvedValue(undefined)
  vi.spyOn(store, 'detectImportable').mockResolvedValue(undefined)
  vi.spyOn(store, 'checkUpstreamMerges').mockResolvedValue(undefined)
  vi.spyOn(store, 'loadJoinNavigation').mockResolvedValue(undefined)
  vi.spyOn(store, 'reconcile').mockResolvedValue(undefined)
  return { store, wrapper: mount(GcStackPanel, { props: { repoPath } }) }
}
beforeEach(() => { setActivePinia(createPinia()); vi.resetAllMocks() })

describe('stack graph provider projection', () => {
  it('loads the backend projection and passes its continuation to the visible graph', async () => {
    const choices = { 'feature/a': 'feature/c' }
    mocks.getStackProviderProjection.mockResolvedValue(projection(choices))
    const { wrapper } = setup()
    await flushPromises()
    await wrapper.findAll('.sp-mode-row button')[0]!.trigger('click')
    expect(mocks.getStackProviderProjection).toHaveBeenCalledWith(repoPath, stack)
    const graph = wrapper.getComponent(GcStackLaneGraph)
    expect(graph.props('nativeChildByBranch')).toEqual(choices)
    const edge = graph.get('[data-stack-edge-child="feature/c"][data-stack-edge-parent="feature/a"]')
    const path = edge.attributes('d')
    if (path === undefined) throw new Error('Missing stack projection edge path')
    const coordinates = path.match(/-?\d+(?:\.\d+)?/g)!.map(Number)
    expect(coordinates).toHaveLength(7)
    expect(coordinates[0]).toBe(coordinates[3])
    expect(coordinates[0]).toBe(coordinates[5])
  })

  it('clears previous choices during refresh and ignores a stale response', async () => {
    let completeFirst!: (value: ReturnType<typeof projection>) => void
    mocks.getStackProviderProjection.mockImplementationOnce(() => new Promise((resolve) => { completeFirst = resolve }))
    const { store, wrapper } = setup()
    await wrapper.findAll('.sp-mode-row button')[0]!.trigger('click')
    mocks.getStackProviderProjection.mockResolvedValue(projection({ 'feature/a': 'feature/c' }))
    store.repoState(repoPath).stacks = [{ ...stack, nativeChainOverrides: [{ forkBranch: 'feature/a', nativeChildBranch: 'feature/c' }] }]
    await flushPromises()
    const graph = wrapper.getComponent(GcStackLaneGraph)
    expect(graph.props('nativeChildByBranch')).toEqual({ 'feature/a': 'feature/c' })
    completeFirst(projection({ 'feature/a': 'feature/b' }))
    await flushPromises()
    expect(graph.props('nativeChildByBranch')).toEqual({ 'feature/a': 'feature/c' })
    mocks.getStackProviderProjection.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'Projection unavailable' } })
    store.repoState(repoPath).stacks = [structuredClone(stack)]
    await flushPromises()
    expect(graph.props('nativeChildByBranch')).toEqual({})
    expect(useMessagesStore().items.some(item => item.text === 'Projection unavailable')).toBe(true)
    expect(wrapper.text()).not.toContain('Projection unavailable')
  })
})
