import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcFlowStepList from '@/components/molecules/GcFlowStepList.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import type { FlowDefinition, FlowSimulation } from '@/types/generated/bindings'

const nodes = [
  { id: 'package', label: 'Package received' },
  { id: 'worker', label: 'Run agents' },
  { id: 'done', label: 'Cleanup' },
] as FlowDefinition['nodes']
const events = [
  { node_id: 'package', outcome: 'received', attempt: 0 },
  { node_id: 'worker', outcome: 'failed', attempt: 0 },
  { node_id: 'done', outcome: null, attempt: 0 },
] as FlowSimulation['events']

describe('GcFlowStepList', () => {
  it('keeps event order, shows node labels and marks the current step', async () => {
    const wrapper = mount(GcFlowStepList, { props: { events, nodes, currentStep: 1 } })
    const rows = wrapper.findAll('li')
    expect(rows).toHaveLength(3)
    expect(rows[0]?.get('button').text()).toContain('Package received')
    expect(rows[1]?.get('button').text()).toContain('Run agents')
    expect(rows[2]?.get('button').text()).toContain('Cleanup')
    expect(rows.map(row => row.get('.flow-step-number').text())).toEqual(['1', '2', '3'])
    expect(rows[1]?.get('button').attributes('aria-current')).toBe('step')
    expect(rows[0]?.get('button').attributes('aria-current')).toBeUndefined()
    expect(rows[1]?.getComponent(GcStatusPill).props()).toMatchObject({ tone: 'danger', label: 'failed' })
    expect(rows[2]?.getComponent(GcStatusPill).props('label')).toBe('done')
    await rows[2]?.get('button').trigger('click')
    expect(wrapper.emitted('select')).toEqual([[2]])
    await wrapper.setProps({ currentStep: 2 })
    expect(wrapper.get('[data-ui="flow.simulation-step"]').text()).toContain('Cleanup')
  })
})
