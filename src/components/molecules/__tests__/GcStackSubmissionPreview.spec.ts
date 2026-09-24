import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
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
    providerProjection: { stackId: 'stack-1', nativeChains: [], baseChains: [], changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [] },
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
    const layers = wrapper.findAll('[data-stack-submission-layers] li')

    expect(layers).toHaveLength(2)
    expect(layers[0].text()).toContain('feature/a')
    expect(layers[0].text()).toContain('c'.repeat(40))
    expect(layers[1].text()).toContain('feature/b')
    expect(layers[1].text()).toContain('d'.repeat(40))
    expect(wrapper.text()).toContain(STACK_COPY.submissionProviderActions)
    expect(wrapper.text()).toContain('Retarget feature/b')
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
    const wrapper = mount(GcStackSubmissionPreview, {
      props: { preview, receipt: null, busy: false },
    })

    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).toBe(STACK_COPY.submissionLeaseAbsent)
    expect(wrapper.get('[data-stack-lease-branch="feature/b"]').text()).toBe('d'.repeat(40))
    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).not.toBe('')
    expect(wrapper.get('[data-stack-lease-branch="feature/a"]').text()).not.toContain('c'.repeat(40))
  })
})
