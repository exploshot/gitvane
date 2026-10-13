import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import GcFlowStartExecution from '@/components/molecules/GcFlowStartExecution.vue'

const props = { title: '', brief: 'Implement the package', plan: '', targetBranch: 'main', unavailable: false, open: true }

describe('GcFlowStartExecution', () => {
  it('requires a package title before execution can start', async () => {
    const wrapper = mount(GcFlowStartExecution, { props })
    expect((wrapper.get('[data-ui="flow.start-execution"]').element as HTMLButtonElement).disabled).toBe(true)
    await wrapper.setProps({ title: 'Implement flow' })
    expect((wrapper.get('[data-ui="flow.start-execution"]').element as HTMLButtonElement).disabled).toBe(false)
  })

  it('reveals the optional plan', async () => {
    const wrapper = mount(GcFlowStartExecution, { props })
    expect(wrapper.find('textarea[aria-label="Supplied plan, one task per line"]').exists()).toBe(false)
    await wrapper.get('[data-ui="flow.plan-disclosure"]').trigger('click')
    expect(wrapper.find('textarea[aria-label="Supplied plan, one task per line"]').exists()).toBe(true)
  })

  it('requires a target branch and emits the chosen branch', async () => {
    const wrapper = mount(GcFlowStartExecution, { props: { ...props, title: 'Implement', targetBranch: '' } })
    expect((wrapper.get('[data-ui="flow.start-execution"]').element as HTMLButtonElement).disabled).toBe(true)
    await wrapper.get('[data-ui="flow.target-branch"]').setValue('release/qa')
    expect(wrapper.emitted('update:targetBranch')?.at(-1)).toEqual(['release/qa'])
  })
})
