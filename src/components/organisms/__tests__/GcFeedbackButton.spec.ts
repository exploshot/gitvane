import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import GcFeedbackButton from '@/components/organisms/GcFeedbackButton.vue'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

const { getFeedbackKinds, submitFeedback } = vi.hoisted(() => ({ getFeedbackKinds: vi.fn(), submitFeedback: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getFeedbackKinds, submitFeedback } }))

beforeEach(() => {
  setActivePinia(createPinia())
  getFeedbackKinds.mockReset().mockResolvedValue({ status: 'ok', data: [{ id: 'kind-1', name: 'Question' }] })
  submitFeedback.mockReset()
})
afterEach(() => { document.body.innerHTML = '' })

describe('native feedback form', () => {
  it('defaults to anonymous, hides the email field and sends the anonymous reporter', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    const checkbox = wrapper.get<HTMLInputElement>('[data-ui="feedback.anonymous"]')
    expect(checkbox.element.checked).toBe(true)
    expect(wrapper.find('[data-ui="feedback.email"]').exists()).toBe(false)
    await wrapper.get('[data-ui="feedback.summary"]').setValue('The selected row moved')
    await wrapper.get('textarea').setValue('Steps entered by the user.')
    submitFeedback.mockResolvedValue({ status: 'ok', data: { issueId: 'QA-1' } })
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledTimes(1)
    expect(submitFeedback).toHaveBeenCalledWith({
      reporter: { kind: 'anonymous' },
      summary: 'The selected row moved',
      description: 'Steps entered by the user.',
      kindId: 'kind-1',
    })
    expect(useMessagesStore().items.at(-1)?.text).toBe('Thanks, feedback received')
    expect(useToastStore().items.at(-1)?.message).toBe('Thanks, feedback received')
    expect(useToastStore().items.at(-1)?.message).not.toContain('QA-1')
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('reveals a required email field when anonymous is turned off, and blocks submission until it is valid', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.anonymous"]').setValue(false)
    const emailInput = wrapper.get<HTMLInputElement>('[data-ui="feedback.email"]')
    expect(emailInput.element.required).toBe(true)
    await wrapper.get('[data-ui="feedback.summary"]').setValue('The selected row moved')
    await wrapper.get('textarea').setValue('Steps entered by the user.')
    expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    await emailInput.setValue('not-an-email')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes('valid email'))).toBe(true)
    expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    expect(submitFeedback).not.toHaveBeenCalled()
    await emailInput.setValue('qa@example.test')
    submitFeedback.mockResolvedValue({ status: 'ok', data: { issueId: 'QA-2' } })
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledWith({
      reporter: { kind: 'named', email: 'qa@example.test' },
      summary: 'The selected row moved',
      description: 'Steps entered by the user.',
      kindId: 'kind-1',
    })
    expect(useToastStore().items.at(-1)?.message).toBe('Thanks, feedback received: QA-2')
    wrapper.unmount()
  })

  it('clears the email field and drops it from the draft when anonymous is turned back on', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.anonymous"]').setValue(false)
    await wrapper.get('[data-ui="feedback.email"]').setValue('qa@example.test')
    await wrapper.get('[data-ui="feedback.anonymous"]').setValue(true)
    expect(wrapper.find('[data-ui="feedback.email"]').exists()).toBe(false)
    await wrapper.get('[data-ui="feedback.anonymous"]').setValue(false)
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.email"]').element.value).toBe('')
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
    expect(useMessagesStore().items.at(-1)?.text).toContain('Check your email')
    wrapper.unmount()
  })

  it('submits another report after reopening with a cleared form', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.summary"]').setValue('First report')
    submitFeedback.mockResolvedValue({ status: 'ok', data: { issueId: 'QA-3' } })
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('form').exists()).toBe(true)
    expect(wrapper.get('[data-ui="feedback.summary"]').element.value).toBe('')
    await wrapper.get('[data-ui="feedback.summary"]').setValue('Second report')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledTimes(2)
    expect(submitFeedback).toHaveBeenLastCalledWith({
      reporter: { kind: 'anonymous' }, summary: 'Second report', description: '', kindId: 'kind-1',
    })
    expect(useMessagesStore().items.at(-1)).toMatchObject({ text: 'Thanks, feedback received', count: 1 })
    wrapper.unmount()
  })

  it('shows unavailable service errors and disables submission', async () => {
    getFeedbackKinds.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Form requires browser verification' } })
    const wrapper = mount(GcFeedbackButton, { global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.text).toContain('browser verification')
    expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    expect(submitFeedback).not.toHaveBeenCalled()
    wrapper.unmount()
  })
})
