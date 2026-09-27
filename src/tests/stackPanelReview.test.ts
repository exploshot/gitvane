import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import { useStacksStore } from '@/stores/stacks'
import { STACK_NODE_VERDICT_LABELS, STACK_UNIMPORTABLE_REASON_LABELS } from '@/constants/stacks'
import { STACK_OUTCOME_LABELS, STACK_VERDICT_COLORS } from '@/constants/stackView'
import { diamondStackFixture, graphiteImportPreviewFixture, linearStackFixture, stackNodePreview, stackPreviewFixture } from '@/tests/support/stackFixtures'
import type { Stack, StackNodeOutcome } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ getStackProviderProjection: vi.fn() }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})

enableAutoUnmount(afterEach)
const repoPath = '/qa/review'
const outcomes: StackNodeOutcome[] = [
  { kind: 'inSync' }, { kind: 'parentMoved', movedParents: ['main'] },
  { kind: 'tipMovedExternally' }, { kind: 'parentMovedAndTipMovedExternally', movedParents: ['main'] },
  { kind: 'parentMerged', mergedParents: [{ parentBranch: 'main', mergeKind: 'squash' }] },
  { kind: 'conflicted' }, { kind: 'orphaned' },
  { kind: 'joinBlocked', unmergedSecondaryParents: ['feature/c'] },
]

function setup() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const stacks = useStacksStore()
  for (const action of ['load', 'loadRecoveries', 'loadRestorePoints', 'detectImportable', 'checkUpstreamMerges', 'loadJoinNavigation', 'reconcile'] as const) {
    vi.spyOn(stacks, action).mockResolvedValue(undefined)
  }
  const stack = diamondStackFixture()
  const state = stacks.repoState(repoPath)
  state.stacks = [stack]
  state.selectedStackId = stack.id
  state.loadState = 'ready'
  const wrapper = mount(GcStackPanel, { attachTo: document.body, props: { repoPath }, global: { plugins: [pinia] } })
  return { stacks, state, stack, wrapper }
}

beforeEach(() => {
  vi.clearAllMocks()
  mocks.getStackProviderProjection.mockImplementation(async (_repoPath: string, stack: Stack) => ({
    status: 'ok', data: {
      stackId: stack.id, nativeChildByBranch: {}, nativeChains: [], baseChains: [],
      changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
    },
  }))
})
afterEach(() => { document.body.innerHTML = '' })

describe('stack panel review regressions', () => {
  it('renders a linear Graphite import preview in one straight lane', async () => {
    const { state, wrapper } = setup()
    const base = linearStackFixture()
    const stack = linearStackFixture({
      id: 'linear-graphite-import',
      nodes: ['t/a', 't/b', 't/c'].map((branchName) => ({ ...base.nodes[0]!, branchName })),
      edges: [['t/a', 'main'], ['t/b', 't/a'], ['t/c', 't/b']]
        .map(([childBranch, parentBranch]) => ({ ...base.edges[0]!, childBranch, parentBranch })),
    })
    state.importDetection = {
      kind: 'importable', tool: 'graphite',
      preview: graphiteImportPreviewFixture({ stacks: [stack], unimportable: [] }),
    }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    const dots = review.findAll('circle')
    expect(stack.nodes.length).toBeGreaterThan(1)
    expect(dots).toHaveLength(stack.nodes.length + 1)
    expect(new Set(dots.map((dot) => dot.attributes('cx'))).size).toBe(1)
  })

  it('keeps the real teleported import review visible after opening it', async () => {
    const { state, wrapper } = setup()
    state.importDetection = { kind: 'importable', tool: 'graphite', preview: graphiteImportPreviewFixture() }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    expect(review.isVisible()).toBe(true)
    expect(wrapper.get('[data-stack-build-preview]').isVisible()).toBe(false)
  })

  it('draws the excluded Graphite branch and recorded fork edge in the import review', async () => {
    const { state, wrapper } = setup()
    const preview = graphiteImportPreviewFixture({ unimportable: [
      { branchName: 'feature/bad-fork', parentBranch: 'feature/a', reason: 'forkNotAncestor' },
    ] })
    state.importDetection = { kind: 'importable', tool: 'graphite', preview }
    await flushPromises()
    await wrapper.get('[data-stack-open-import-preview]').trigger('click')
    await flushPromises()
    const review = wrapper.get('#stack-import-review [data-ui="stacks.import-preview"]')
    expect(review.findAll('[data-branch="feature/bad-fork"]')).toHaveLength(1)
    expect(review.get('[data-branch="feature/bad-fork"]').text()).toContain(STACK_UNIMPORTABLE_REASON_LABELS.forkNotAncestor)
    const edge = review.get('path[data-stack-edge-child="feature/bad-fork"]')
    expect(edge.attributes('data-stack-edge-parent')).toBe('feature/a')
    expect(edge.classes()).toContain('is-unimportable')
    expect(review.findAll('circle.is-unimportable')).toHaveLength(1)
    expect(preview.stacks.flatMap((stack) => stack.nodes).some((node) => node.branchName === 'feature/bad-fork')).toBe(false)
  })

  it.each(outcomes)('renders known $kind reconciliation without Not checked', async (outcome) => {
    const { state, stack, wrapper, stacks } = setup()
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome }))
    await flushPromises()
    expect(stacks.reconcile).toHaveBeenCalledWith(repoPath, stack)
    const row = wrapper.get('[data-branch="feature/a"]')
    expect(row.text()).toContain(STACK_OUTCOME_LABELS[outcome.kind])
    expect(row.text()).not.toContain('Not checked')
  })

  it('prefers refreshed reconciliation to cached join navigation', async () => {
    const { state, stack, wrapper } = setup()
    state.joinNavigation['feature/join'] = {
      stackId: stack.id, branchName: 'feature/join', position: { index: 3, count: 5 },
      parents: [], children: [], join: { gateOpen: false, secondaryParents: [] },
    }
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'orphaned' } }))
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/join"] [data-stack-outcome]').attributes('data-stack-outcome')).toBe('orphaned')
  })

  it('previews the selected subtree with the existing store actions and busy guards', async () => {
    const { wrapper, stacks, stack, state } = setup()
    const restack = vi.spyOn(stacks, 'previewRestack').mockResolvedValue(true)
    const submit = vi.spyOn(stacks, 'previewSubmission').mockResolvedValue(true)
    await flushPromises()
    await wrapper.get('[data-branch="feature/b"] .stack-lane-graph__name').trigger('click')
    await wrapper.get('[data-stack-restack-subtree]').trigger('click')
    expect(restack).toHaveBeenCalledWith(repoPath, stack, 'feature/b')
    await wrapper.get('[data-stack-submit-subtree]').trigger('click')
    expect(submit).toHaveBeenCalledWith(repoPath, stack, 'feature/b')
    state.applyBusy = true
    await flushPromises()
    expect(wrapper.get('[data-stack-restack-subtree]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-stack-submit-subtree]').attributes('disabled')).toBeDefined()
  })

  it('shows preview verdicts and colors ahead of reconciled overview outcomes', async () => {
    const { state, stack, wrapper } = setup()
    state.reconciliationByStack[stack.id] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'inSync' } }))
    state.preview = stackPreviewFixture(stack.id, [stackNodePreview('feature/a', 'needsResolution')])
    await flushPromises()
    expect(wrapper.get('[data-branch="feature/a"]').text()).toContain(STACK_NODE_VERDICT_LABELS.needsResolution)
    expect(wrapper.get('circle').attributes('style')).toBeDefined()
    expect(wrapper.html()).toContain(STACK_VERDICT_COLORS.needsResolution)
  })
})
