import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import GcFeedbackButton from '@/components/organisms/GcFeedbackButton.vue'
import { FEEDBACK_LIMITS, FEEDBACK_PASTED_IMAGE_NAME } from '@/constants/feedback'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

const { getFeedbackKinds, submitFeedback, captureFeedbackView, getFeedbackLogPreview, validateFeedbackImage } = vi.hoisted(() => ({
  getFeedbackKinds: vi.fn(), submitFeedback: vi.fn(), captureFeedbackView: vi.fn(),
  getFeedbackLogPreview: vi.fn(), validateFeedbackImage: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: {
  getFeedbackKinds, submitFeedback, captureFeedbackView, getFeedbackLogPreview, validateFeedbackImage,
} }))

const validPngFixture = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII='
const pngBase64 = validPngFixture
const pngBytes = Uint8Array.from(atob(validPngFixture), character => character.charCodeAt(0))
const pngSignature = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]
const jpegSignature = [0xff, 0xd8, 0xff]
const webpRiff = [0x52, 0x49, 0x46, 0x46]
const webpTag = [0x57, 0x45, 0x42, 0x50]
const webpTagOffset = 8
const viewAttachment = { kind: 'viewScreenshot', fileName: 'view.png', contentType: 'image/png', dataBase64: pngBase64 }
const imageAttachment = { kind: 'userImage', fileName: 'own.png', contentType: 'image/png', dataBase64: pngBase64 }
const logText = 'redacted log\n'
const logAttachment = { kind: 'logs', fileName: 'gitvane.log', contentType: 'text/plain', dataBase64: btoa(logText) }

function pngFile(name: string): File {
  return new File([pngBytes.buffer as ArrayBuffer], name, { type: 'image/png' })
}

function hasImageSignature(attachment: { kind: string; contentType: string; dataBase64: string }): boolean {
  if (attachment.kind === 'logs') return true
  if (attachment.kind === 'viewScreenshot' && attachment.contentType !== 'image/png') return false
  try {
    const bytes = Uint8Array.from(atob(attachment.dataBase64), character => character.charCodeAt(0))
    const startsWith = (signature: number[]): boolean => signature.every((value, index) => bytes[index] === value)
    if (attachment.contentType === 'image/png') return startsWith(pngSignature)
    if (attachment.contentType === 'image/jpeg') return startsWith(jpegSignature)
    if (attachment.contentType === 'image/webp') {
      return startsWith(webpRiff) && webpTag.every((value, index) => bytes[webpTagOffset + index] === value)
    }
    return false
  } catch { return false }
}

function dispatchFiles(target: Element, type: 'paste' | 'drop', files: File[]): void {
  const event = new Event(type, { bubbles: true, cancelable: true })
  Object.defineProperty(event, type === 'paste' ? 'clipboardData' : 'dataTransfer', { value: { files } })
  target.dispatchEvent(event)
}

function dispatchTextDrop(target: Element): Event {
  const event = new Event('drop', { bubbles: true, cancelable: true })
  Object.defineProperty(event, 'dataTransfer', { value: { files: [], types: ['text/plain'] } })
  target.dispatchEvent(event)
  return event
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) =>
    setTimeout(() => callback(performance.now()), 0))
  getFeedbackKinds.mockReset().mockResolvedValue({ status: 'ok', data: [{ id: 'kind-1', name: 'Question' }] })
  submitFeedback.mockReset().mockImplementation(async (draft: { attachments: Array<{
    kind: string; contentType: string; dataBase64: string
  }> }) => draft.attachments.every(hasImageSignature)
    ? { status: 'ok', data: { issueId: 'QA-4' } }
    : { status: 'error', error: { code: 'feedback_attachment_invalid', message: 'Invalid image signature' } })
  captureFeedbackView.mockReset().mockResolvedValue({ status: 'ok', data: viewAttachment })
  getFeedbackLogPreview.mockReset().mockResolvedValue({ status: 'ok', data: { text: logText, attachment: logAttachment } })
  validateFeedbackImage.mockReset().mockResolvedValue({ status: 'ok', data: imageAttachment })
})
afterEach(() => { document.body.innerHTML = ''; vi.unstubAllGlobals() })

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
      attachments: [],
    })
    expect(useMessagesStore().items.at(-1)?.text).toBe('Thanks, feedback received')
    expect(useMessagesStore().items.filter(item => item.text === 'Thanks, feedback received')).toHaveLength(1)
    expect(useToastStore().items.at(-1)?.message).toBe('Thanks, feedback received')
    expect(useToastStore().items.at(-1)?.message).not.toContain('QA-1')
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('reveals a required email field when anonymous is turned off, and blocks submission until it is valid', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    const dialog = new DOMWrapper(document.body.querySelector('[role="dialog"]'))
    expect(dialog.exists()).toBe(true)
    await dialog.get('[data-ui="feedback.anonymous"]').setValue(false)
    const emailInput = dialog.get<HTMLInputElement>('[data-ui="feedback.email"]')
    expect(emailInput.element.required).toBe(true)
    await dialog.get('[data-ui="feedback.summary"]').setValue('The selected row moved')
    await dialog.get('textarea').setValue('Steps entered by the user.')
    expect(dialog.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    await emailInput.setValue('not-an-email')
    expect(dialog.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
    expect(useMessagesStore().items.filter(item => item.text.includes('valid email'))).toHaveLength(1)
    expect(dialog.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    expect(submitFeedback).not.toHaveBeenCalled()
    await emailInput.setValue('qa@example.test')
    submitFeedback.mockResolvedValue({ status: 'ok', data: { issueId: 'QA-2' } })
    await dialog.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledWith({
      reporter: { kind: 'named', email: 'qa@example.test' },
      summary: 'The selected row moved',
      description: 'Steps entered by the user.',
      kindId: 'kind-1',
      attachments: [],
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
    expect(useBackgroundTasksStore().failures.some(failure => failure.subject === 'Send feedback')).toBe(true)
    wrapper.unmount()
  })

  it('keeps a returned submission failure after close and unmount', async () => {
    submitFeedback.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Service unavailable' } })
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.summary"]').setValue('Keep this report')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    expect(tasks.failures).toEqual([expect.objectContaining({ subject: 'Send feedback', message: 'Service unavailable' })])
    expect(useMessagesStore().items.at(-1)?.text).toBe('Service unavailable')
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.summary"]').element.value).toBe('Keep this report')
    await wrapper.get('[data-modal-close]').trigger('click')
    expect(tasks.failures).toEqual([expect.objectContaining({ subject: 'Send feedback', message: 'Service unavailable' })])
    wrapper.unmount()
    expect(tasks.failures).toEqual([expect.objectContaining({ subject: 'Send feedback', message: 'Service unavailable' })])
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
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.summary"]').element.value).toBe('')
    await wrapper.get('[data-ui="feedback.summary"]').setValue('Second report')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledTimes(2)
    expect(submitFeedback).toHaveBeenLastCalledWith({
      reporter: { kind: 'anonymous' }, summary: 'Second report', description: '', kindId: 'kind-1', attachments: [],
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

  it('tracks kind loading and abandons it when the modal closes', async () => {
    let resolveKinds: ((value: { status: 'ok'; data: Array<{ id: string; name: string }> }) => void) | undefined
    getFeedbackKinds.mockReturnValueOnce(new Promise<{ status: 'ok'; data: Array<{ id: string; name: string }> }>(
      resolve => { resolveKinds = resolve }))
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.some(task => task.subject === 'Load feedback kinds')).toBe(true)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    await wrapper.get('[data-modal-close]').trigger('click')
    expect(tasks.tasks).toHaveLength(0)
    resolveKinds?.({ status: 'ok', data: [{ id: 'kind-1', name: 'Question' }] })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('tracks attachment-free submission and settles it after success', async () => {
    let resolveSubmission: ((value: { status: 'ok'; data: { issueId: string } }) => void) | undefined
    submitFeedback.mockReturnValueOnce(new Promise<{ status: 'ok'; data: { issueId: string } }>(
      resolve => { resolveSubmission = resolve }))
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.summary"]').setValue('Keep this draft')
    await wrapper.get('form').trigger('submit')
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.some(task => task.subject === 'Send feedback')).toBe(true)
    expect(wrapper.get('button[type="submit"]').attributes('disabled')).toBeDefined()
    expect(wrapper.text()).not.toContain('Sending…')
    resolveSubmission?.({ status: 'ok', data: { issueId: 'QA-5' } })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('adds a current-view screenshot before the modal reopens and removes it', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    captureFeedbackView.mockImplementation(async () => {
      expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
      expect(useBackgroundTasksStore().tasks.some(task => task.subject === 'Capturing feedback screenshot')).toBe(true)
      return { status: 'ok', data: viewAttachment }
    })
    await wrapper.get('[data-ui="feedback.screenshot"]').setValue(true)
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    expect(captureFeedbackView).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="feedback.thumbnail"]').attributes('src')).toContain(viewAttachment.dataBase64)
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.screenshot"]').element.checked).toBe(true)
    await wrapper.get('[data-ui="feedback.remove"]').trigger('click')
    expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(false)
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.screenshot"]').element.checked).toBe(false)
    wrapper.unmount()
  })

  it('waits for two animation frames with the modal hidden before capture', async () => {
    const frames: FrameRequestCallback[] = []
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    captureFeedbackView.mockImplementation(async () => {
      expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
      return { status: 'ok', data: viewAttachment }
    })
    await wrapper.get('[data-ui="feedback.screenshot"]').setValue(true)
    await flushPromises()
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    expect(frames).toHaveLength(1)
    expect(captureFeedbackView).not.toHaveBeenCalled()
    frames.shift()?.(performance.now())
    await flushPromises()
    expect(frames).toHaveLength(1)
    expect(captureFeedbackView).not.toHaveBeenCalled()
    frames.shift()?.(performance.now())
    await vi.waitFor(() => expect(captureFeedbackView).toHaveBeenCalledTimes(1))
    expect(wrapper.find('[role="dialog"]').exists()).toBe(true)
    wrapper.unmount()
  })

  it('adds and removes a selected image after backend validation', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    validateFeedbackImage.mockImplementation(async () => {
      expect(useBackgroundTasksStore().tasks.some(task => task.subject === 'Validating feedback images')).toBe(true)
      return { status: 'ok', data: imageAttachment }
    })
    const file = pngFile('own.png')
    const input = wrapper.get<HTMLInputElement>('[data-ui="feedback.images"]')
    Object.defineProperty(input.element, 'files', { configurable: true, value: [file] })
    await input.trigger('change')
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    expect(validateFeedbackImage).toHaveBeenCalledWith('own.png', pngBase64)
    expect(wrapper.get('[data-ui="feedback.thumbnail"]').attributes('alt')).toBe('own.png')
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    await wrapper.get('[data-ui="feedback.remove"]').trigger('click')
    expect(wrapper.find('[data-ui="feedback.attachment"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('validates an image pasted into the modal', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    dispatchFiles(wrapper.get('[role="dialog"]').element, 'paste', [pngFile('paste.png')])
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    expect(validateFeedbackImage).toHaveBeenCalledWith('paste.png', pngBase64)
    expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true)
    wrapper.unmount()
  })

  it('names an unnamed image pasted into the modal', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    dispatchFiles(wrapper.get('[role="dialog"]').element, 'paste', [pngFile('')])
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    expect(validateFeedbackImage).toHaveBeenCalledWith(`${FEEDBACK_PASTED_IMAGE_NAME}.png`, pngBase64)
    wrapper.unmount()
  })

  it('validates an image dropped into the modal', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    dispatchFiles(wrapper.get('[role="dialog"]').element, 'drop', [pngFile('drop.png')])
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    expect(validateFeedbackImage).toHaveBeenCalledWith('drop.png', pngBase64)
    expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true)
    wrapper.unmount()
  })

  it('does not cancel a text drop into the modal', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    const event = dispatchTextDrop(wrapper.get('[role="dialog"]').element)
    expect(event.defaultPrevented).toBe(false)
    expect(validateFeedbackImage).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('routes invalid images to the message centre', async () => {
    validateFeedbackImage.mockResolvedValue({ status: 'error', error: { code: 'feedback_attachment_invalid', message: 'Invalid image signature' } })
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    dispatchFiles(wrapper.get('[role="dialog"]').element, 'paste', [new File(['bad'], 'bad.png', { type: 'image/png' })])
    await vi.waitFor(() => expect(useMessagesStore().items.at(-1)?.text).toBe('Invalid image signature'))
    expect(wrapper.find('[data-ui="feedback.attachment"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe('Invalid image signature')
    expect(useMessagesStore().items.filter(item => item.text === 'Invalid image signature')).toHaveLength(1)
    expect(useToastStore().items.at(-1)?.message).toBe('Invalid image signature')
    expect(useBackgroundTasksStore().failures.some(failure => failure.subject === 'Validating feedback images')).toBe(true)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('reports the attachment count cap without validating another image', async () => {
    validateFeedbackImage.mockImplementation(async (fileName: string) => ({ status: 'ok', data: {
      ...imageAttachment, fileName,
    } }))
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    const files = Array.from({ length: FEEDBACK_LIMITS.attachments + 1 }, (_, index) =>
      pngFile(`image-${index}.png`))
    dispatchFiles(wrapper.get('[role="dialog"]').element, 'drop', files)
    await vi.waitFor(() => expect(wrapper.findAll('[data-ui="feedback.attachment"]')).toHaveLength(FEEDBACK_LIMITS.attachments))
    expect(validateFeedbackImage).toHaveBeenCalledTimes(FEEDBACK_LIMITS.attachments)
    expect(wrapper.findAll('[data-ui="feedback.attachment"]').length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-ui="feedback.attachment"]')).toHaveLength(FEEDBACK_LIMITS.attachments)
    expect(useMessagesStore().items.at(-1)?.text).toContain('Too many attachments')
    wrapper.unmount()
  })

  it('reports capture failure to the message centre', async () => {
    captureFeedbackView.mockResolvedValue({ status: 'error', error: { code: 'feedback_snapshot_failed', message: 'Snapshot unavailable' } })
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.screenshot"]').setValue(true)
    await vi.waitFor(() => expect(useMessagesStore().items.at(-1)?.text).toBe('Snapshot unavailable'))
    expect(wrapper.find('[data-ui="feedback.attachment"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe('Snapshot unavailable')
    expect(useToastStore().items.at(-1)?.message).toBe('Snapshot unavailable')
    expect(useBackgroundTasksStore().failures.some(failure => failure.subject === 'Capturing feedback screenshot')).toBe(true)
    expect(wrapper.find('[role="dialog"]').exists()).toBe(true)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('reports unavailable logs without selecting them', async () => {
    getFeedbackLogPreview.mockResolvedValue({ status: 'error', error: { code: 'feedback_logs_unavailable', message: 'No app log' } })
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.logs"]').setValue(true)
    await flushPromises()
    expect(wrapper.find('[data-ui="feedback.log-preview"]').exists()).toBe(false)
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.logs"]').element.checked).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe('No app log')
    expect(useToastStore().items.at(-1)?.message).toBe('No app log')
    expect(useBackgroundTasksStore().failures.some(failure => failure.subject === 'Loading redacted feedback logs')).toBe(true)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('shows exact redacted logs before they can be submitted and removes them', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.logs"]').element.checked).toBe(false)
    getFeedbackLogPreview.mockImplementation(async () => {
      expect(useBackgroundTasksStore().tasks.some(task => task.subject === 'Loading redacted feedback logs')).toBe(true)
      return { status: 'ok', data: { text: logText, attachment: logAttachment } }
    })
    await wrapper.get('[data-ui="feedback.logs"]').setValue(true)
    await flushPromises()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    const preview = wrapper.get<HTMLTextAreaElement>('[data-ui="feedback.log-preview"]')
    expect(preview.element.value).toBe(logText)
    expect(preview.element.readOnly).toBe(true)
    expect(submitFeedback).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="feedback.logs"]').setValue(false)
    expect(wrapper.find('[data-ui="feedback.log-preview"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('sends only previewed attachments and resets them after success', async () => {
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.screenshot"]').setValue(true)
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    dispatchFiles(wrapper.get('[role="dialog"]').element, 'drop', [pngFile('own.png')])
    await vi.waitFor(() => expect(wrapper.findAll('[data-ui="feedback.thumbnail"]')).toHaveLength(2))
    await wrapper.get('[data-ui="feedback.logs"]').setValue(true)
    await flushPromises()
    expect(wrapper.findAll('[data-ui="feedback.thumbnail"]')).toHaveLength(2)
    expect(wrapper.get<HTMLTextAreaElement>('[data-ui="feedback.log-preview"]').element.value).toBe(logText)
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledWith({
      reporter: { kind: 'anonymous' }, summary: '', description: '', kindId: 'kind-1',
      attachments: [viewAttachment, imageAttachment, logAttachment],
    })
    expect(useMessagesStore().items.at(-1)?.text).toBe('Thanks, feedback received')
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="feedback.attachment"]').exists()).toBe(false)
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.logs"]').element.checked).toBe(false)
    expect(wrapper.get<HTMLInputElement>('[data-ui="feedback.screenshot"]').element.checked).toBe(false)
    wrapper.unmount()
  })

  it('rejects an attachment without an image signature in the submit mock', async () => {
    captureFeedbackView.mockResolvedValue({ status: 'ok', data: { ...viewAttachment, dataBase64: btoa('png') } })
    const wrapper = mount(GcFeedbackButton, { attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.get('[data-ui="feedback.open"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="feedback.screenshot"]').setValue(true)
    await vi.waitFor(() => expect(wrapper.find('[data-ui="feedback.thumbnail"]').exists()).toBe(true))
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(submitFeedback).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.at(-1)?.text).toBe('Invalid image signature')
    expect(useToastStore().items.at(-1)?.message).toBe('Invalid image signature')
    wrapper.unmount()
  })
})
