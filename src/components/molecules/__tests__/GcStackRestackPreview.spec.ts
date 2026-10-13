import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackRestackPreview from '@/components/molecules/GcStackRestackPreview.vue'
import {
  branchTipsFixture,
  diamondPreviewAllVerdicts,
  diamondStackFixture,
} from '@/tests/support/stackFixtures'

function previewProps() {
  return {
    stack: diamondStackFixture(),
    preview: diamondPreviewAllVerdicts(),
    nextSteps: { pushBranches: [], retargetBranches: [] },
    applying: false,
    blocked: false,
    branchTips: branchTipsFixture(),
  }
}

describe('GcStackRestackPreview', () => {
  it('keeps parent context and before/after refs together in each table row', () => {
    const props = previewProps()
    const wrapper = mount(GcStackRestackPreview, { props })
    const rows = wrapper.findAll('tbody tr')
    expect(props.stack.nodes.length).toBeGreaterThan(1)
    expect(rows).toHaveLength(props.stack.nodes.length)
    props.stack.nodes.forEach((node) => {
      const row = rows.find((entry) => entry.find(`[data-stack-before="${node.branchName}"]`).exists())
      expect(row).toBeDefined()
      expect(row?.find(`[data-stack-after="${node.branchName}"]`).exists()).toBe(true)
      const edge = props.stack.edges.find((entry) => entry.primary && entry.childBranch === node.branchName)
      expect(edge).toBeDefined()
      expect(row?.text()).toContain(edge?.parentBranch)
    })
    expect(wrapper.find('[data-stack-resolution-tier]').exists()).toBe(false)
    expect(wrapper.get('[data-stack-preview-graphs]').element.tagName).toBe('DETAILS')
    expect(wrapper.get('[data-stack-preview-graphs]').attributes('open')).toBeUndefined()
  })

  it('emits cancel and disables actions during apply', async () => {
    const wrapper = mount(GcStackRestackPreview, { props: previewProps() })
    expect(wrapper.find('[data-stack-apply-restack]').exists()).toBe(true)
    expect(wrapper.find('[data-stack-cancel-restack]').exists()).toBe(true)
    await wrapper.get('[data-ui="stacks.restack.cancel"]').trigger('click')
    expect(wrapper.emitted('cancel')).toHaveLength(1)
    await wrapper.setProps({ applying: true })
    expect(wrapper.get('[data-ui="stacks.restack.cancel"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="stacks.restack.confirm"]').attributes('disabled')).toBeDefined()
  })
})
