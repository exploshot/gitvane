import { createPinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcToastHost from '@/components/organisms/GcToastHost.vue'
import { LAYER } from '@/constants/layers'
import { MODAL_LAYER } from '@/constants/modal'
import { MIN_HIT_TARGET_CLASSES } from '@/constants/shell'
import { TOAST_ERROR_MS, TOAST_NOTICE_MS, TOAST_SUCCESS_MS, TOAST_VISIBLE_LIMIT, useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
enableAutoUnmount(afterEach)
beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())
it('dismisses each severity after its duration and resolves a successful retry in Messages', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  const retry = vi.fn(async () => {})
  store.show({ key: 'error', kind: 'error', message: 'Save failed', action: { label: 'Retry', run: retry } })
  store.show({ key: 'warning', kind: 'warning', message: 'View partially restored' })
  expect(useMessagesStore(pinia).items.filter(item => item.text === 'Save failed')).toHaveLength(1)
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  await vi.advanceTimersByTimeAsync(TOAST_NOTICE_MS)
  expect(wrapper.get('[role="alert"]').text()).toContain('Save failed')
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  await wrapper.get('[role="alert"] button').trigger('click')
  expect(retry).toHaveBeenCalledTimes(1)
  await vi.advanceTimersByTimeAsync(TOAST_ERROR_MS - TOAST_NOTICE_MS)
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  expect(store.items).toHaveLength(0)
  expect(useMessagesStore(pinia).items.some(item => item.text === 'Save failed')).toBe(false)
})
it('caps visible notifications and links to the Messages list', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  for (let index = 0; index < TOAST_VISIBLE_LIMIT + 2; index += 1) {
    store.show({ key: `failure-${index}`, kind: 'error', message: `Failure ${index}` })
  }
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  expect(wrapper.findAll('[role="alert"]')).toHaveLength(TOAST_VISIBLE_LIMIT)
  expect(wrapper.text()).toContain('+2 more')
  await vi.advanceTimersByTimeAsync(TOAST_ERROR_MS)
  expect(store.items).toHaveLength(0)
})
it('clears a stacked warning group after the notice timeout while retaining Messages', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  const warningCount = TOAST_VISIBLE_LIMIT + 1
  for (let index = 0; index < warningCount; index += 1) {
    store.show({ key: `warning-${index}`, kind: 'warning', message: `Warning ${index}` })
  }
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  expect(wrapper.findAll('[role="status"]')).toHaveLength(TOAST_VISIBLE_LIMIT)
  expect(wrapper.text()).toContain('+1 more')
  expect(useMessagesStore(pinia).items).toHaveLength(warningCount)
  await vi.advanceTimersByTimeAsync(TOAST_NOTICE_MS)
  expect(store.items).toHaveLength(0)
  expect(wrapper.text()).not.toContain('+1 more')
  expect(useMessagesStore(pinia).items).toHaveLength(warningCount)
})
it('keeps the original deadline when a hidden warning becomes visible', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  const warningCount = TOAST_VISIBLE_LIMIT + 1
  for (let index = 0; index < warningCount; index += 1) {
    store.show({ key: `warning-${index}`, kind: 'warning', message: `Warning ${index}` })
  }
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  const hiddenId = store.items[0]?.id
  const elapsedMs = TOAST_NOTICE_MS / 2
  expect(hiddenId).toBeDefined()
  expect(wrapper.text()).toContain('+1 more')
  await vi.advanceTimersByTimeAsync(elapsedMs)
  const visibleId = store.items[warningCount - 1]?.id
  if (visibleId === undefined) throw new Error('Missing visible warning')
  store.dismiss(visibleId)
  await nextTick()
  expect(wrapper.text()).not.toContain('+1 more')
  expect(store.items.some(item => item.id === hiddenId)).toBe(true)
  await vi.advanceTimersByTimeAsync(TOAST_NOTICE_MS - elapsedMs)
  expect(store.items).toHaveLength(0)
  expect(useMessagesStore(pinia).items).toHaveLength(warningCount)
})
it('restarts visible and hidden timers when warnings become errors', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  const warningCount = TOAST_VISIBLE_LIMIT + 1
  for (let index = 0; index < warningCount; index += 1) {
    store.show({ key: `warning-${index}`, kind: 'warning', message: `Warning ${index}`, journaled: true })
  }
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  const hidden = store.items[0]
  const visible = store.items[warningCount - 1]
  if (hidden === undefined || visible === undefined) throw new Error('Missing warnings')
  const elapsedMs = TOAST_NOTICE_MS / 2
  await vi.advanceTimersByTimeAsync(elapsedMs)
  store.update({ key: hidden.key, kind: 'error', message: 'Hidden error' })
  store.update({ key: visible.key, kind: 'error', message: 'Visible error' })
  await nextTick()
  const deadline = Date.now() + TOAST_ERROR_MS
  expect(store.items.find(item => item.id === hidden.id)?.expiresAt).toBe(deadline)
  expect(store.items.find(item => item.id === visible.id)?.expiresAt).toBe(deadline)
  await vi.advanceTimersByTimeAsync(TOAST_NOTICE_MS - elapsedMs)
  expect(store.items.some(item => item.id === hidden.id)).toBe(true)
  expect(store.items.some(item => item.id === visible.id)).toBe(true)
  expect(wrapper.findAll('[role="alert"]')).toHaveLength(2)
  await vi.advanceTimersByTimeAsync(TOAST_ERROR_MS - (TOAST_NOTICE_MS - elapsedMs))
  expect(store.items).toHaveLength(0)
})
it('pauses warning dismissal while hovered', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  store.show({ key: 'warning', kind: 'warning', message: 'Warning' })
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  await wrapper.get('[role="status"]').trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(TOAST_NOTICE_MS * 2)
  expect(store.items).toHaveLength(1)
  await wrapper.get('[role="status"]').trigger('mouseleave')
  await vi.advanceTimersByTimeAsync(TOAST_NOTICE_MS)
  expect(store.items).toHaveLength(0)
})
it('pauses error dismissal while hovered', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  store.show({ key: 'error', kind: 'error', message: 'Failure' })
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  await wrapper.get('[role="alert"]').trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(TOAST_ERROR_MS * 2)
  expect(store.items).toHaveLength(1)
  await wrapper.get('[role="alert"]').trigger('mouseleave')
  await vi.advanceTimersByTimeAsync(TOAST_ERROR_MS)
  expect(store.items).toHaveLength(0)
})
it('NGG-1676 gives every toast dismiss button a 24 px hit target', () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  store.show({ key: 'error', kind: 'error', message: 'Save failed' })
  store.show({ key: 'warning', kind: 'warning', message: 'View partially restored' })
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  const dismissButtons = wrapper.findAll('[data-toast-dismiss]')
  expect(dismissButtons).toHaveLength(store.items.length)
  expect(dismissButtons.length).toBeGreaterThan(0)
  for (const button of dismissButtons) expect(button.classes()).toEqual(expect.arrayContaining(MIN_HIT_TARGET_CLASSES.split(' ')))
})

it('pauses success dismissal while hovered or focused', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  store.show({ key: 'saved', kind: 'success', message: 'Saved' })
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  await wrapper.get('[role="status"]').trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS * 2)
  expect(store.items).toHaveLength(1)
  await wrapper.get('[role="status"]').trigger('mouseleave')
  await wrapper.get('[role="status"]').trigger('focusin')
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS * 2)
  expect(store.items).toHaveLength(1)
  await wrapper.get('[role="status"]').trigger('focusout')
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS)
  await nextTick()
  expect(store.items).toHaveLength(0)
})
it('keeps a backend error banner intact with long technical details and a working retry', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  const details = `history metadata process failed: ${'x'.repeat(4096)}\n${'stderr line\n'.repeat(200)}`
  let release: () => void = () => undefined
  const retry = vi.fn(() => new Promise<void>(resolve => { release = resolve }))
  store.show({ key: 'history', kind: 'error', message: 'Could not load history', details, action: { label: 'Retry', run: retry } })
  expect(useMessagesStore(pinia).items.filter(item => item.text === 'Could not load history')).toHaveLength(1)
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  const alerts = wrapper.findAll('[role="alert"]')
  expect(alerts).toHaveLength(1)
  const detail = alerts[0]!.get('[data-technical-details]')
  expect(detail.text()).toBe(details.trim())
  expect(detail.classes()).toEqual(expect.arrayContaining(['overflow-auto', 'whitespace-pre-wrap']))
  const action = alerts[0]!.get('[data-toast-action]')
  await action.trigger('click')
  await nextTick()
  expect(retry).toHaveBeenCalledTimes(1)
  expect(action.attributes('disabled')).toBeDefined()
  await action.trigger('click')
  expect(retry).toHaveBeenCalledTimes(1)
  release()
  await flushPromises()
  await nextTick()
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  expect(useMessagesStore(pinia).items.filter(item => item.text === 'Could not load history')).toHaveLength(0)
})
it('layers the toast host above the modal scrim', () => {
  const wrapper = mount(GcToastHost, { global: { plugins: [createPinia()] } })
  expect(Number(wrapper.get('[data-ui="toast-host"]').element.style.zIndex)).toBe(LAYER.toast)
  expect(LAYER.toast).toBeGreaterThan(MODAL_LAYER)
})
it('runs a toast action while a modal is open without closing the modal', async () => {
  const pinia = createPinia()
  const run = vi.fn(async () => {})
  const close = vi.fn()
  useToastStore(pinia).show({ key: 'reapprove', kind: 'warning', message: 'Review needed', action: { label: 'Review', run } })
  const host = defineComponent({
    components: { GcModal, GcToastHost },
    setup: () => ({ close }),
    template: '<div><GcModal :open="true" title="Connect" @close="close"><button>Body</button></GcModal><GcToastHost /></div>',
  })
  const wrapper = mount(host, { attachTo: document.body, global: { plugins: [pinia] } })
  await nextTick()
  const action = wrapper.get('[data-toast-action]').element
  action.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
  action.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  await flushPromises()
  expect(run).toHaveBeenCalledTimes(1)
  expect(close).not.toHaveBeenCalled()
  expect(document.body.querySelector('[role="dialog"]')).not.toBeNull()
  wrapper.unmount()
})
