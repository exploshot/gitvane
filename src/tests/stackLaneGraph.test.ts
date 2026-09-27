import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { diamondStackFixture } from '@/tests/support/stackFixtures'

describe('GcStackLaneGraph', () => {
  it('reveals a hidden descendant selected by the branch walk', async () => {
    const stack = diamondStackFixture()
    const wrapper = mount(GcStackLaneGraph, { props: { stack, selectedBranch: 'feature/a' } })
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
    await wrapper.get('[data-branch="feature/a"] .stack-lane-graph__toggle').trigger('click')
    expect(wrapper.findAll('[data-branch]')).toHaveLength(2)
    expect(wrapper.emitted('select')).toEqual([['feature/a']])
    await wrapper.setProps({ selectedBranch: 'feature/d' })
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
    expect(wrapper.get('[data-branch="feature/d"] button').attributes('aria-pressed')).toBe('true')
  })

  it('resets collapsed branches when switching stacks', async () => {
    const stack = diamondStackFixture()
    const wrapper = mount(GcStackLaneGraph, { props: { stack } })
    await wrapper.get('[data-branch="feature/a"] .stack-lane-graph__toggle').trigger('click')
    expect(wrapper.findAll('[data-branch]')).toHaveLength(2)
    await wrapper.setProps({ stack: { ...stack, id: 'another-stack' } })
    expect(wrapper.findAll('[data-branch]')).toHaveLength(stack.nodes.length + 1)
  })
})
