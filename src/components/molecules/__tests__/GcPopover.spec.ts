import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { nextTick } from 'vue'
import { afterEach, describe, expect, it } from 'vitest'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { LAYER } from '@/constants/layers'

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

describe('GcPopover', () => {
  it('renders an inline consumer class on the panel root', async () => {
    const wrapper = mount(GcPopover, {
      props: { label: 'Details', inline: true },
      attrs: { class: 'consumer-panel' },
      attachTo: document.body,
    })
    await nextTick()
    const panel = wrapper.get('section[role="dialog"]').element
    expect(wrapper.element).toBe(panel)
    expect(panel.classList.contains('consumer-panel')).toBe(true)
    expect(panel.classList.contains('gc-surface--island')).toBe(true)
  })

  it('renders an island dialog and exposes its DOM element', async () => {
    const wrapper = mount(GcPopover, {
      props: { label: 'Details', focusOnOpen: true },
      slots: { default: '<button type="button">Action</button>' },
      attachTo: document.body,
    })
    await nextTick()
    const panel = document.querySelector<HTMLElement>('section[role="dialog"]')
    expect(panel).not.toBeNull()
    expect(panel?.classList.contains('gc-surface--island')).toBe(true)
    expect(wrapper.emitted('element')?.[0]?.[0]).toBe(panel)
    expect(document.activeElement).toBe(panel)
  })

  it('closes on Escape and returns focus to its anchor', async () => {
    const trigger = document.createElement('button')
    document.body.append(trigger)
    trigger.focus()
    const wrapper = mount(GcPopover, { attachTo: document.body,
      props: { label: 'Details', anchor: trigger, focusOnOpen: true } })
    await nextTick()
    await nextTick()
    expect(document.activeElement).not.toBe(trigger)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await nextTick()
    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(document.activeElement).toBe(trigger)
  })

  it('closes on an outside pointer press without returning focus to its anchor', async () => {
    const trigger = document.createElement('button')
    document.body.append(trigger)
    const wrapper = mount(GcPopover, { attachTo: document.body,
      props: { label: 'Details', anchor: trigger, focusOnOpen: true } })
    await nextTick()
    await nextTick()
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(document.activeElement).not.toBe(trigger)
  })

  it('places a positioned popover on the menu layer by default', async () => {
    const trigger = document.createElement('button')
    document.body.append(trigger)
    mount(GcPopover, { attachTo: document.body, props: { label: 'Details', anchor: trigger, placement: 'belowStart' } })
    await flushPromises()
    expect(document.querySelector<HTMLElement>('section[role="dialog"]')?.style.zIndex).toBe(String(LAYER.menu))
  })

  it('keeps the layer prop after placement', async () => {
    const trigger = document.createElement('button')
    document.body.append(trigger)
    mount(GcPopover, { attachTo: document.body, props: { label: 'Details', anchor: trigger, placement: 'belowStart', layer: LAYER.listbox } })
    await flushPromises()
    expect(document.querySelector<HTMLElement>('section[role="dialog"]')?.style.zIndex).toBe(String(LAYER.listbox))
  })
})
