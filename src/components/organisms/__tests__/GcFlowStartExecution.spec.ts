import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import GcFlowStartExecution from '@/components/organisms/GcFlowStartExecution.vue'

const props = { title: '', brief: 'Implement the package', plan: '', unavailable: false }

describe('GcFlowStartExecution', () => {
  it('requires a package title before execution can start', async () => {
    const wrapper = mount(GcFlowStartExecution, { props })
    expect((wrapper.get('[data-ui="flow.start-execution"]').element as HTMLButtonElement).disabled).toBe(true)
    await wrapper.setProps({ title: 'Implement flow' })
    expect((wrapper.get('[data-ui="flow.start-execution"]').element as HTMLButtonElement).disabled).toBe(false)
  })
})
