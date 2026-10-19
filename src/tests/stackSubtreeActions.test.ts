import { mount, flushPromises } from '@vue/test-utils'
import GcStackRestackPreview from '@/components/molecules/GcStackRestackPreview.vue'
import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import { STACK_COPY, STACK_REFUSAL_COPY } from '@/constants/stacks'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { isStackScopeExclusion, skippedStackBranches } from '@/composables/useStackPlan'
import { useStacksStore } from '@/stores/stacks'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { diamondStackFixture, providerBinding, stackNodePreview, stackOperationFixture, stackPreviewFixture } from '@/tests/support/stackFixtures'
import type { StackSubmissionPreview } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ getStackProviderProjection: vi.fn(), previewStackRestack: vi.fn(), applyStackRestack: vi.fn(), previewStackSubmission: vi.fn(), confirmStackSubmission: vi.fn() }))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})
const repoPath = '/qa/subtree'
const rootBranch = 'feature/b'
const stack = diamondStackFixture()
function setup() {
  const store = useStacksStore()
  vi.spyOn(store, 'reload').mockResolvedValue(undefined)
  store.repoState(repoPath).stacks = [stack]
  store.selectStack(repoPath, stack.id)
  return store
}
function submissionPreview(): StackSubmissionPreview {
  const layer = { branchName: rootBranch, tipOid: 'a'.repeat(40), providerBinding: null }
  return {
    rootBranch, repositoryIdentity: stack.repositoryIdentity, stackId: stack.id,
    stackSchemaVersion: stack.schemaVersion, trunkBranch: stack.trunkBranch, remoteName: 'origin',
    layersBottomToTop: [layer], observedRemoteTips: stack.nodes.map((node) => ({ branchName: node.branchName, tip: { kind: 'absent' } })),
    providerSyncSteps: [], plannedActions: [{ kind: 'leasePush', layer, leaseFence: { kind: 'absent' } }],
    providerProjection: { stackId: stack.id, nativeChains: [], nativeChildByBranch: {}, baseChains: [], changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [] },
  }
}
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  mocks.getStackProviderProjection.mockResolvedValue({ status: 'ok', data: submissionPreview().providerProjection })
})

describe('subtree stack actions', () => {
  it('does not invent a trunk parent for an orphan in the restack table', () => {
    const orphaned = { ...stack, edges: stack.edges.filter((edge) => edge.childBranch !== rootBranch) }
    const preview = { ...stackPreviewFixture(stack.id, [stackNodePreview(rootBranch, 'clean')]), rootBranch }
    const wrapper = mount(GcStackRestackPreview, { props: {
      stack: orphaned, preview, nextSteps: { pushBranches: [], retargetBranches: [] },
      applying: false, blocked: false, branchTips: new Map(),
    } })
    const row = wrapper.get(`[data-stack-before="${rootBranch}"]`).element.closest('tr')
    expect(row).not.toBeNull()
    expect(row!.querySelectorAll('td')[1]!.textContent).toBe('—')
    wrapper.unmount()
  })

  it('does not label siblings unchanged in a subtree restack table', () => {
    const preview = { ...stackPreviewFixture(stack.id, [stackNodePreview(rootBranch, 'clean'), stackNodePreview('feature/c', 'needsResolution')]), rootBranch }
    const wrapper = mount(GcStackRestackPreview, { props: {
      stack, preview, nextSteps: { pushBranches: [rootBranch, 'feature/c'], retargetBranches: [{ branchName: 'feature/c', targetBranch: 'main' }] },
      applying: false, blocked: false, branchTips: new Map(),
    } })
    expect(wrapper.findAll('[data-stack-before]').map((row) => row.attributes('data-stack-before')))
      .toEqual([rootBranch, 'feature/join', 'feature/d'])
    expect(wrapper.find('[data-stack-before="feature/c"]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-preview-conflicts]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-verdict-count="needsResolution"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-stack-next-step]')).toHaveLength(1)
    expect(wrapper.get('[data-stack-next-step]').text()).toContain(rootBranch)
    wrapper.unmount()
  })

  it('hides sibling warnings, chains, actions and leases from a subtree preview', async () => {
    const preview = submissionPreview()
    const sibling = 'feature/c'
    preview.providerProjection.unprojectedEdges = [
      { childBranch: sibling, parentBranch: 'feature/a', reason: 'fanOutSibling' },
      { childBranch: rootBranch, parentBranch: 'main', reason: 'crossRepository' },
    ]
    preview.providerProjection.nativeChains = [
      { bottomToTopBranches: [sibling] }, { bottomToTopBranches: ['feature/a', rootBranch] },
    ]
    preview.providerProjection.baseChains = preview.providerProjection.nativeChains
    preview.plannedActions.push(
      { kind: 'retargetBase', branchName: sibling, binding: providerBinding(102, 'main'), projectedBase: { branchName: sibling, targetBranch: 'main' } },
      { kind: 'retargetBase', branchName: rootBranch, binding: providerBinding(101, 'main'), projectedBase: { branchName: rootBranch, targetBranch: 'main' } },
      { kind: 'createNativeStack', projectedChain: { bottomToTopBranches: [sibling] }, bindings: [providerBinding(102, 'main')] },
      { kind: 'createNativeStack', projectedChain: { bottomToTopBranches: [rootBranch, sibling] }, bindings: [providerBinding(101, 'main'), providerBinding(102, 'main')] },
    )
    preview.observedRemoteTips = preview.observedRemoteTips.map((entry) => entry.branchName === sibling
      ? { branchName: sibling, tip: { kind: 'atOid', oid: 'sibling-only-tip' } } : entry)
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })
    expect(wrapper.find('[data-stack-unprojected-edges]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-native-chains]').findAll('p')).toHaveLength(1)
    expect(wrapper.get('[data-stack-base-chains]').findAll('p')).toHaveLength(1)
    expect(wrapper.get('[data-stack-submission-provider-actions]').findAll('li')).toHaveLength(1)
    expect(wrapper.findAll('[data-stack-lease-branch]')).toHaveLength(1)
    expect(wrapper.text()).toContain(rootBranch)
    expect(wrapper.text()).not.toContain(sibling)
    expect(wrapper.text()).not.toContain('feature/a')
    expect(wrapper.text()).not.toContain('sibling-only-tip')
    await wrapper.setProps({ preview: { ...preview, rootBranch: null } })
    expect(wrapper.find('[data-stack-unprojected-edges]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-submission-provider-actions]').findAll('li')).toHaveLength(4)
    expect(wrapper.text()).toContain(sibling)
    wrapper.unmount()
    const store = setup()
    mocks.previewStackSubmission.mockResolvedValueOnce({ status: 'ok', data: preview })
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(true)
    expect(useMessagesStore().items.some(item => item.detail?.includes(rootBranch))).toBe(true)
    expect(useMessagesStore().items.some(item => item.detail?.includes(sibling))).toBe(false)
    mocks.previewStackSubmission.mockResolvedValueOnce({ status: 'ok', data: { ...preview, rootBranch: null } })
    expect(await store.previewSubmission(repoPath, stack)).toBe(true)
    expect(useMessagesStore().items.some(item => item.detail?.includes(sibling))).toBe(true)
  })

  it('keeps a planned lease fence distinct from the observed tip', () => {
    const preview = submissionPreview()
    preview.observedRemoteTips = [{ branchName: rootBranch, tip: { kind: 'atOid', oid: 'observed-tip' } }]
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })
    expect(wrapper.get(`[data-stack-lease-branch="${rootBranch}"]`).text()).toBe(STACK_COPY.submissionLeaseAbsent)
    expect(wrapper.get(`[data-stack-observed-branch="${rootBranch}"]`).text()).toBe('observed-tip')
    wrapper.unmount()
  })

  it.each([false, true])('renders the observed tip independently of a planned push (%s)', (hasPush) => {
    const preview = submissionPreview()
    const layer = preview.layersBottomToTop[0]
    preview.observedRemoteTips = [
      { branchName: 'feature/other', tip: { kind: 'absent' } },
      { branchName: layer.branchName, tip: { kind: 'atOid', oid: layer.tipOid } },
    ]
    preview.plannedActions = hasPush ? [{ kind: 'leasePush', layer, leaseFence: { kind: 'atOid', oid: layer.tipOid } }] : []
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })
    expect(wrapper.findAll('[data-stack-lease-branch]')).toHaveLength(1)
    expect(wrapper.get(`[data-stack-lease-branch="${rootBranch}"]`).text()).toBe(layer.tipOid)
    expect(wrapper.get(`[data-stack-observed-branch="${rootBranch}"]`).text()).toBe(layer.tipOid)
    expect(wrapper.text()).not.toContain(STACK_COPY.submissionLeaseMissing)
    wrapper.unmount()
  })

  it.each([false, true])('distinguishes an absent branch from an unavailable observation with a planned push (%s)', async (hasPush) => {
    const preview = submissionPreview()
    preview.plannedActions = hasPush ? preview.plannedActions : []
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })
    expect(wrapper.get(`[data-stack-lease-branch="${rootBranch}"]`).text()).toBe(STACK_COPY.submissionLeaseAbsent)
    expect(wrapper.text()).not.toContain(STACK_COPY.submissionLeaseMissing)
    await wrapper.setProps({ preview: { ...preview, plannedActions: [], observedRemoteTips: [] } })
    expect(wrapper.get(`[data-stack-lease-branch="${rootBranch}"]`).text()).toBe(STACK_COPY.submissionLeaseMissing)
    expect(wrapper.get(`[data-stack-observed-branch="${rootBranch}"]`).text()).toBe(STACK_COPY.submissionLeaseMissing)
    wrapper.unmount()
  })

  it('distinguishes durable subtree exclusions from user skips', () => {
    const operation = stackOperationFixture({ steps: [] })
    const excluded = {
      ordinal: 0, branchName: 'feature/a', state: 'skipped' as const, resolution: null, resolutionDetail: null,
      action: { kind: 'refUpdate' as const, refName: 'refs/heads/feature/a', expectedOid: 'a'.repeat(40), newOid: 'a'.repeat(40), backupRef: `refs/ngg/stack-scope-excluded/${operation.id}/feature/a` },
    }
    const skipped = {
      ...excluded, ordinal: 1, branchName: rootBranch,
      action: { ...excluded.action, refName: `refs/heads/${rootBranch}`, backupRef: `refs/ngg/stack-backup/${operation.id}/${rootBranch}` },
    }
    operation.steps = [excluded, skipped]
    expect(isStackScopeExclusion(operation, excluded)).toBe(true)
    expect(isStackScopeExclusion(operation, skipped)).toBe(false)
    const result = skippedStackBranches(operation, stack)
    expect(result.roots).toEqual([rootBranch])
    expect([...result.branches]).toEqual([rootBranch, 'feature/join', 'feature/d'])
  })

  it('does not mark an excluded join subtree skipped through its secondary parent', () => {
    const operation = stackOperationFixture({ steps: [] })
    const skippedBranch = 'feature/c'
    operation.steps = [skippedBranch, 'feature/join', 'feature/d'].map((branchName, ordinal) => ({
      ordinal, branchName, state: 'skipped', resolution: null, resolutionDetail: null,
      action: {
        kind: 'refUpdate', refName: `refs/heads/${branchName}`, expectedOid: 'a'.repeat(40), newOid: 'a'.repeat(40),
        backupRef: `refs/ngg/${branchName === skippedBranch ? 'stack-backup' : 'stack-scope-excluded'}/${operation.id}/${branchName}`,
      },
    }))
    const result = skippedStackBranches(operation, stack)
    expect(result.roots).toEqual([skippedBranch])
    expect([...result.branches]).toEqual([skippedBranch])
  })

  it('carries scope through restack preview and apply while retaining full stack topology', async () => {
    const store = setup()
    const preview = { ...stackPreviewFixture(stack.id, [stackNodePreview(rootBranch, 'clean')]), rootBranch }
    mocks.previewStackRestack.mockResolvedValue({ status: 'ok', data: preview })
    expect(await store.previewRestack(repoPath, stack, rootBranch)).toBe(true)
    expect(mocks.previewStackRestack).toHaveBeenCalledWith(repoPath, stack, rootBranch)
    mocks.applyStackRestack.mockResolvedValue({ status: 'ok', data: stackOperationFixture() })
    vi.spyOn(store, 'load').mockResolvedValue(undefined)
    vi.spyOn(store, 'loadRestorePoints').mockResolvedValue(undefined)
    vi.spyOn(store, 'afterMutation').mockResolvedValue(undefined)
    expect(await store.applyRestack(repoPath, stack, preview)).toBe(true)
    expect(mocks.applyStackRestack).toHaveBeenCalledWith(repoPath, stack, preview, expect.any(Object))
    expect(store.stateFor(repoPath).stacks[0].nodes).toHaveLength(stack.nodes.length)
  })

  it('carries subtree scope through submission preview and confirmation', async () => {
    const store = setup()
    const preview = submissionPreview()
    mocks.previewStackSubmission.mockResolvedValue({ status: 'ok', data: preview })
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(true)
    expect(mocks.previewStackSubmission).toHaveBeenCalledWith({ repoPath, stackId: stack.id, rootBranch })
    mocks.confirmStackSubmission.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'unavailable' } })
    const rendered = store.stateFor(repoPath).submissionPreview
    expect(rendered).not.toBeNull()
    await store.confirmSubmission(repoPath, rendered!)
    expect(mocks.confirmStackSubmission).toHaveBeenCalledWith({ repoPath, preview }, expect.any(Object))
  })

  it('scopes rejected override notices to the submitted forks and retains whole-stack notices', async () => {
    const preview = submissionPreview()
    preview.providerProjection.rejectedOverrides = [
      { forkBranch: 'feature/c', nativeChildBranch: 'feature/outside', reason: 'childUnbound' },
      { forkBranch: rootBranch, nativeChildBranch: 'feature/join', reason: 'childIsJoin' },
    ]
    const store = setup()
    mocks.previewStackSubmission.mockResolvedValueOnce({ status: 'ok', data: preview })
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(true)
    const messages = useMessagesStore()
    expect(messages.items.filter(item => item.detail?.includes(rootBranch))).toHaveLength(1)
    expect(messages.items.some(item => item.detail?.includes('feature/c'))).toBe(false)
    const wholePreview = { ...preview, rootBranch: null }
    mocks.previewStackSubmission.mockResolvedValueOnce({ status: 'ok', data: wholePreview })
    expect(await store.previewSubmission(repoPath, stack)).toBe(true)
    expect(messages.items.some(item => item.detail?.includes('feature/c'))).toBe(true)
  })

  it('shows a typed unavailable ancestor base refusal for subtree submission', async () => {
    const store = setup()
    for (const action of ['load', 'loadRecoveries', 'loadRestorePoints', 'detectImportable', 'checkUpstreamMerges', 'loadJoinNavigation', 'reconcile'] as const) {
      vi.spyOn(store, action).mockResolvedValue(undefined)
    }
    store.repoState(repoPath).loadState = 'ready'
    useRepositoryStore().$patch({ repoPath, loadState: 'ready' })
    const wrapper = mount(GcStackPanel, { props: { repoPath } })
    mocks.previewStackSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'stack', message: 'private backend detail', refusal: { kind: 'stack', reason: 'stackSubmissionBaseUnavailable' },
    } })
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(false)
    await flushPromises()
    expect(useMessagesStore().items.some(item => item.text === STACK_REFUSAL_COPY.stackSubmissionBaseUnavailable)).toBe(true)
    expect(wrapper.find('[data-stack-submission-preview-error]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('private backend detail')
    wrapper.unmount()
  })

  it('rejects whole-stack responses to scoped preview requests', async () => {
    const store = setup()
    mocks.previewStackRestack.mockResolvedValue({ status: 'ok', data: stackPreviewFixture(stack.id, [stackNodePreview(rootBranch, 'clean')]) })
    mocks.previewStackSubmission.mockResolvedValue({ status: 'ok', data: { ...submissionPreview(), rootBranch: null } })
    expect(await store.previewRestack(repoPath, stack, rootBranch)).toBe(false)
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(false)
    expect(useMessagesStore().items.find(item => item.identity.subject === JSON.stringify([repoPath, `preview:${JSON.stringify([stack.id, rootBranch])}`]))?.text).toBe(STACK_COPY.ipcFailed)
    expect(useMessagesStore().items.some(item => item.identity?.kind === 'stack-submission')).toBe(true)
  })
})
