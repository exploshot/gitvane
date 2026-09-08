import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcFeedbackButton from '@/components/organisms/GcFeedbackButton.vue'

const { getFeedbackKinds, submitFeedback } = vi.hoisted(() => ({ getFeedbackKinds: vi.fn(), submitFeedback: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getFeedbackKinds, submitFeedback } }))

beforeEach(() => {
  getFeedbackKinds.mockReset().mockResolvedValue({ status: 'ok', data: [{ id: 'kind-1', name: 'Question' }] })
  submitFeedback.mockReset()
})
afterEach(() => { document.body.innerHTML = '' })

describe('native feedback form', () => {
  it('loads the server form choices and sends only explicitly entered values', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('input')
    expect(inputs).toHaveLength(2)
    await inputs[0]!.setValue('qa@example.test')
    await inputs[1]!.setValue('The selected row moved')
    await wrapper.get('textarea').setValue('Steps entered by the user.')
    submitFeedback.mockResolvedValue({ status: 'ok', data: { issueId: 'QA-1' } })
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledTimes(1)
    expect(submitFeedback).toHaveBeenCalledWith({ email: 'qa@example.test', summary: 'The selected row moved', description: 'Steps entered by the user.', kindId: 'kind-1' })
    expect(wrapper.get('[role="status"]').text()).toContain('QA-1')
    expect(wrapper.find('form').exists()).toBe(false)
    wrapper.unmount()
  })

  it('retains the draft on a rejected IPC call and never retries automatically', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('textarea').setValue('Keep these reproduction steps')
    submitFeedback.mockRejectedValue(new Error('connection closed'))
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledTimes(1)
    expect(wrapper.get('textarea').element.value).toBe('Keep these reproduction steps')
    expect(wrapper.get('[role="alert"]').text()).toContain('Check your email')
    wrapper.unmount()
  })

  it('shows unavailable service errors and disables submission', async () => {
    getFeedbackKinds.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Form requires browser verification' } })
    const wrapper = mount(GcFeedbackButton, { global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toContain('browser verification')
    expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    expect(submitFeedback).not.toHaveBeenCalled()
    wrapper.unmount()
  })
})
