import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
import { STACK_MODE_COPY, STACK_UNPROJECTED_LABELS } from '@/constants/stackModes'
import { STACK_COPY } from '@/constants/stacks'
import type {
  StackProviderBinding,
  StackSubmissionPreview,
  StackSubmissionReceipt,
} from '@/types/generated/bindings'

function bindingFixture(): StackProviderBinding {
  return {
    provider: 'gitHub', accountId: 'acct', remoteRepositoryId: 'owner/repo', sourceRepositoryId: null,
    changeRequestNumber: 17, lastSeenHeadOid: 'f'.repeat(40), targetBranch: 'main', state: 'open',
  }
}

function projectedBaseFixture() {
  return { branchName: 'feature/b', targetBranch: 'main' }
}

function previewFixture(): StackSubmissionPreview {
  const firstLayer = { branchName: 'feature/a', tipOid: 'a'.repeat(40), providerBinding: null }
  const secondLayer = { branchName: 'feature/b', tipOid: 'b'.repeat(40), providerBinding: null }
  return {
    repositoryIdentity: 'repo', stackId: 'stack-1', stackSchemaVersion: 1, trunkBranch: 'main', remoteName: 'origin',
    rootBranch: null,
    layersBottomToTop: [firstLayer, secondLayer],
    observedRemoteTips: [
      { branchName: firstLayer.branchName, tip: { kind: 'atOid', oid: 'c'.repeat(40) } },
      { branchName: secondLayer.branchName, tip: { kind: 'atOid', oid: 'd'.repeat(40) } },
    ],
    providerSyncSteps: [],
    plannedActions: [
      { kind: 'leasePush', layer: firstLayer, leaseFence: { kind: 'atOid', oid: 'c'.repeat(40) } },
      { kind: 'leasePush', layer: secondLayer, leaseFence: { kind: 'atOid', oid: 'd'.repeat(40) } },
      { kind: 'retargetBase', branchName: 'feature/b', binding: bindingFixture(), projectedBase: projectedBaseFixture() },
    ],
    providerProjection: { stackId: 'stack-1', nativeChains: [], nativeChildByBranch: {}, baseChains: [], changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [] },
  }
}

function receiptFixture(outcome: StackSubmissionReceipt['outcome']): StackSubmissionReceipt {
  return { operationId: 'submission-1', outcome }
}

describe('GcStackSubmissionPreview', () => {
  it('renders layers bottom to top with lease fences', () => {
    const wrapper = mount(GcStackSubmissionPreview, {
      props: { preview: previewFixture(), receipt: null, busy: false },
    })
    const layers = wrapper.findAll('[data-stack-submission-layers] tr')

    expect(layers).toHaveLength(2)
    expect(layers[0].text()).toContain('feature/a')
    expect(layers[0].text()).toContain('c'.repeat(40))
    expect(layers[1].text()).toContain('feature/b')
    expect(layers[1].text()).toContain('d'.repeat(40))
    expect(wrapper.text()).toContain(STACK_COPY.submissionProviderActions)
    expect(wrapper.text()).toContain('Retarget feature/b')
  })

  it('renders a create change request action with its branch and target', () => {
    const preview = previewFixture()
    preview.plannedActions.push({
      kind: 'createChangeRequest', branchName: 'feature/a', targetBranch: 'main',
      accountId: 'acct', repository: { provider: 'gitHub', remoteRepositoryId: 'owner/repo' },
    })
    const wrapper = mount(GcStackSubmissionPreview, {
      props: { preview, receipt: null, busy: false },
    })

    expect(wrapper.get('[data-stack-submission-provider-actions]').text()).toContain('Create PR for feature/a targeting main')
  })

  it('renders a lease rejection with both OIDs and the inconsistent pull requests', () => {
    const receipt = receiptFixture({
      kind: 'rejected',
      firstRejection: {
        kind: 'leasePush',
        layer: previewFixture().layersBottomToTop[0],
        leaseFence: { kind: 'atOid', oid: 'c'.repeat(40) },
        observedRemoteTip: { kind: 'atOid', oid: 'e'.repeat(40) },
      },
      inconsistentProviderBindings: [{
        ...bindingFixture(),
      }],
      unattemptedActions: [{ kind: 'retargetBase', branchName: 'feature/b', binding: bindingFixture(), projectedBase: projectedBaseFixture() }],
    })
    const wrapper = mount(GcStackSubmissionPreview, {
      props: { preview: null, receipt, busy: false },
    })

    expect(wrapper.text()).toContain('c'.repeat(40))
    expect(wrapper.text()).toContain('e'.repeat(40))
    expect(wrapper.text()).toContain('owner/repo#17')
    expect(wrapper.text()).toContain('Retarget feature/b')
  })

  it('renders an uncertain delivery naming the unconfirmed action', () => {
    const receipt = receiptFixture({
      kind: 'uncertain',
      delivery: {
        confirmedActions: [],
        uncertainAction: {
          kind: 'retargetBase', branchName: 'feature/b',
          binding: bindingFixture(), projectedBase: projectedBaseFixture(),
        },
        unattemptedActions: [],
      },
    })
    const wrapper = mount(GcStackSubmissionPreview, {
      props: { preview: null, receipt, busy: false },
    })

    expect(wrapper.text()).toContain(STACK_COPY.submissionCheckProvider)
    expect(wrapper.text()).toContain('Retarget feature/b')
  })

  it('renders an absent remote tip distinctly from an OID', () => {
    const preview = previewFixture()
    preview.observedRemoteTips[0].tip = { kind: 'absent' }
    const firstAction = preview.plannedActions[0]
    expect(firstAction.kind).toBe('leasePush')
    if (firstAction.kind === 'leasePush') firstAction.leaseFence = { kind: 'absent' }
    const wrapper = mount(GcStackSubmissionPreview, {
      props: { preview, receipt: null, busy: false },
    })

    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).toBe(STACK_COPY.submissionLeaseAbsent)
    expect(wrapper.get('[data-stack-lease-branch="feature/b"]').text()).toBe('d'.repeat(40))
    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).not.toBe('')
    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).not.toContain('c'.repeat(40))
  })
  it('shows planned fences separately from remote observations', () => {
    const preview = previewFixture()
    preview.observedRemoteTips[0].tip = { kind: 'atOid', oid: 'e'.repeat(40) }
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })

    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).toBe('c'.repeat(40))
    expect(wrapper.get('[data-stack-observed-branch="feature/a"]').text()).toBe('e'.repeat(40))
  })

  it('renders native and base chains with every unprojected reason', () => {
    const preview = previewFixture()
    preview.providerProjection.nativeChains = [{ bottomToTopBranches: ['feature/a', 'feature/b'] }]
    preview.providerProjection.baseChains = [{ bottomToTopBranches: ['feature/a', 'feature/c'] }]
    preview.providerProjection.unprojectedEdges = [
      { childBranch: 'feature/b', parentBranch: 'feature/c', reason: 'secondaryParent' },
      { childBranch: 'feature/c', parentBranch: 'feature/a', reason: 'fanOutSibling' },
      { childBranch: 'feature/d', parentBranch: 'feature/a', reason: 'crossRepository' },
    ]
    preview.providerProjection.rejectedOverrides = [{ forkBranch: 'feature/a', nativeChildBranch: 'feature/b', reason: 'childIsJoin' }]
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview, receipt: null, busy: false } })

    expect(wrapper.get('[data-stack-native-chains]').text()).toContain(['feature/a', 'feature/b'].join(STACK_MODE_COPY.chainSeparator))
    expect(wrapper.get('[data-stack-base-chains]').text()).toContain(['feature/a', 'feature/c'].join(STACK_MODE_COPY.chainSeparator))
    const rows = wrapper.findAll('[data-stack-unprojected-edges] tbody tr')
    expect(rows).toHaveLength(3)
    preview.providerProjection.unprojectedEdges.forEach((edge, index) => {
      expect(rows[index].text()).toContain(edge.childBranch)
      expect(rows[index].text()).toContain(edge.parentBranch)
      expect(rows[index].text()).toContain(STACK_UNPROJECTED_LABELS[edge.reason])
    })
    expect(wrapper.get('[data-stack-rejected-overrides]').text()).toContain('Child is a join')
  })

  it('emits confirmation and cancel and disables both while busy', async () => {
    const wrapper = mount(GcStackSubmissionPreview, { props: { preview: previewFixture(), receipt: null, busy: false } })
    await wrapper.get('[data-stack-submission-confirm]').trigger('click')
    await wrapper.get('[data-stack-submission-cancel]').trigger('click')
    expect(wrapper.emitted('confirm')).toHaveLength(1)
    expect(wrapper.emitted('cancel')).toHaveLength(1)
    await wrapper.setProps({ busy: true })
    expect(wrapper.get('[data-stack-submission-confirm]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-stack-submission-cancel]').attributes('disabled')).toBeDefined()
  })

})
