import { mount, flushPromises } from '@vue/test-utils'
import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import { STACK_COPY, STACK_REFUSAL_COPY } from '@/constants/stacks'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { isStackScopeExclusion, skippedStackBranches } from '@/composables/useStackPlan'
import { useStacksStore } from '@/stores/stacks'
import { diamondStackFixture, stackNodePreview, stackOperationFixture, stackPreviewFixture } from '@/tests/support/stackFixtures'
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
  it.each([false, true])('renders the observed tip independently of a planned push (%s)', (hasPush) => {
    const preview = submissionPreview()
    const layer = preview.layersBottomToTop[0]
    preview.observedRemoteTips = [
      { branchName: 'feature/other', tip: { kind: 'absent' } },
      { branchName: layer.branchName, tip: { kind: 'atOid', oid: layer.tipOid } },
    ]
    preview.plannedActions = hasPush ? preview.plannedActions : []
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
    await wrapper.setProps({ preview: { ...preview, observedRemoteTips: [] } })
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
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })
    const notices = wrapper.get('[data-stack-rejected-overrides]')
    expect(notices.findAll('p')).toHaveLength(1)
    expect(notices.text()).toContain(rootBranch)
    expect(notices.text()).not.toContain('feature/c')
    await wrapper.setProps({ preview: { ...preview, rootBranch: null } })
    expect(wrapper.get('[data-stack-rejected-overrides]').findAll('p')).toHaveLength(2)
    wrapper.unmount()
  })

  it('shows a typed unavailable ancestor base refusal for subtree submission', async () => {
    const store = setup()
    for (const action of ['load', 'loadRecoveries', 'loadRestorePoints', 'detectImportable', 'checkUpstreamMerges', 'loadJoinNavigation', 'reconcile'] as const) {
      vi.spyOn(store, action).mockResolvedValue(undefined)
    }
    store.repoState(repoPath).loadState = 'ready'
    const wrapper = mount(GcStackPanel, { props: { repoPath } })
    mocks.previewStackSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'stack', message: 'private backend detail', refusal: { kind: 'stack', reason: 'stackSubmissionBaseUnavailable' },
    } })
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(false)
    await flushPromises()
    expect(wrapper.get('[data-stack-submission-preview-error]').text()).toContain(STACK_REFUSAL_COPY.stackSubmissionBaseUnavailable)
    expect(wrapper.text()).not.toContain('private backend detail')
    wrapper.unmount()
  })

  it('rejects whole-stack responses to scoped preview requests', async () => {
    const store = setup()
    mocks.previewStackRestack.mockResolvedValue({ status: 'ok', data: stackPreviewFixture(stack.id, [stackNodePreview(rootBranch, 'clean')]) })
    mocks.previewStackSubmission.mockResolvedValue({ status: 'ok', data: { ...submissionPreview(), rootBranch: null } })
    expect(await store.previewRestack(repoPath, stack, rootBranch)).toBe(false)
    expect(await store.previewSubmission(repoPath, stack, rootBranch)).toBe(false)
    expect(store.stateFor(repoPath).previewError?.code).toBe('validation')
    expect(store.stateFor(repoPath).submissionPreviewError?.code).toBe('validation')
  })
})
