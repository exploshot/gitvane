import { mount } from '@vue/test-utils'
import { defineComponent, nextTick } from 'vue'
import { afterEach, describe, expect, it } from 'vitest'

import GcModal from '@/components/atoms/GcModal.vue'

const TITLE = 'Discard changes'

function open(slot = '<button id="confirm">Discard</button><button id="cancel">Cancel</button>', initial = true, closeOnEvent = false) {
  const host = defineComponent({
    components: { GcModal },
    data: () => ({ open: initial, closed: 0 }),
    template: `<div><button id="opener"></button>
      <GcModal :open="open" title="${TITLE}" @close="closed += 1; ${closeOnEvent ? 'open = false' : ''}">${slot}</GcModal></div>`,
  })
  return mount(host, { attachTo: document.body })
}

function dialog(): HTMLElement {
  const element = document.body.querySelector<HTMLElement>('[role="dialog"]')
  if (element === null) throw new Error('dialog is not rendered')
  return element
}

function press(key: string, shiftKey = false): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, shiftKey, bubbles: true, cancelable: true })
  document.activeElement?.dispatchEvent(event)
  return event
}

afterEach(() => { document.body.innerHTML = '' })

describe('GcModal', () => {
  it('renders an inline consumer class on the dialog root and closes on outside press', async () => {
    const wrapper = mount(GcModal, {
      attachTo: document.body,
      props: { open: true, inline: true, title: TITLE, panelClass: 'consumer-panel' },
    })
    await nextTick()
    const panel = wrapper.get('section[role="dialog"]').element
    expect(wrapper.element).toBe(panel)
    expect(panel.classList.contains('consumer-panel')).toBe(true)
    expect(panel.getAttribute('aria-modal')).toBe('true')
    await wrapper.get('.gc-modal-inline-scrim').trigger('mousedown')
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('renders a labelled modal dialog', async () => {
    open()
    await nextTick()

    const element = dialog()
    expect(element.getAttribute('aria-modal')).toBe('true')
    const labelledBy = element.getAttribute('aria-labelledby')
    expect(labelledBy).not.toBeNull()
    expect(document.getElementById(labelledBy ?? '')?.textContent).toBe(TITLE)
  })

  it('places secondary and primary actions in a right-aligned footer', async () => {
    const wrapper = mount(GcModal, {
      attachTo: document.body,
      props: { open: true, title: TITLE },
      slots: { actions: '<button data-secondary>Cancel</button><button data-primary>Discard</button>' },
    })
    await nextTick()
    const footer = dialog().querySelector<HTMLElement>('.gc-modal-actions')
    expect(footer).not.toBeNull()
    expect([...dialog().querySelectorAll('.gc-modal-actions button')].map(button => button.textContent)).toEqual(['Cancel', 'Discard'])
    wrapper.unmount()
  })

  it('moves focus to the first control when it opens', async () => {
    open()
    await nextTick()
    await nextTick()

    expect(document.activeElement?.getAttribute('data-modal-close')).toBe('')
  })

  it('keeps the close control focusable when the body has no controls', async () => {
    open('<p>nothing here</p>')
    await nextTick()
    await nextTick()

    expect(document.activeElement?.getAttribute('data-modal-close')).toBe('')
  })

  it('wraps Tab from the last control back to the first', async () => {
    open()
    await nextTick()
    await nextTick()
    const focusable = dialog().querySelectorAll<HTMLElement>('button, input, textarea, select, a[href]')
    expect(focusable.length).toBeGreaterThanOrEqual(2)
    document.querySelector<HTMLElement>('#cancel')?.focus()

    const event = press('Tab')

    expect(document.activeElement?.getAttribute('data-modal-close')).toBe('')
    expect(event.defaultPrevented).toBe(true)
  })

  it('wraps Shift+Tab from the close control to the last body control', async () => {
    open()
    await nextTick()
    await nextTick()

    press('Tab', true)

    expect(document.activeElement?.id).toBe('cancel')
  })

  it('never lets Tab reach a control outside the dialog', async () => {
    open()
    await nextTick()
    await nextTick()
    const outside = document.querySelector<HTMLElement>('#opener')

    document.querySelector<HTMLElement>('#cancel')?.focus()
    press('Tab')

    expect(document.activeElement).not.toBe(outside)
    expect(dialog().contains(document.activeElement)).toBe(true)
  })

  it('emits close on Escape', async () => {
    const wrapper = open()
    await nextTick()
    await nextTick()

    const event = press('Escape')

    expect(wrapper.vm.closed).toBe(1)
    expect(event.defaultPrevented).toBe(true)
  })

  it('emits close from the header close button', async () => {
    const wrapper = open()
    await nextTick()
    document.body.querySelector<HTMLElement>('[data-modal-close]')?.click()

    expect(wrapper.vm.closed).toBe(1)
  })

  it('emits close on a scrim press but not on a press inside the dialog', async () => {
    const wrapper = open()
    await nextTick()

    dialog().dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    expect(wrapper.vm.closed).toBe(0)

    const scrim = dialog().parentElement
    scrim?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    expect(wrapper.vm.closed).toBe(1)
  })

  it('restores focus to the opener when it closes', async () => {
    const wrapper = open(undefined, false)
    const opener = document.querySelector<HTMLElement>('#opener')
    opener?.focus()
    await wrapper.setData({ open: true })
    await nextTick()
    expect(document.activeElement?.getAttribute('data-modal-close')).toBe('')

    await wrapper.setData({ open: false })
    await nextTick()

    expect(document.activeElement).toBe(opener)
  })

  it('restores focus to the opener after Escape', async () => {
    const wrapper = open(undefined, false, true)
    const opener = document.querySelector<HTMLElement>('#opener')
    opener?.focus()
    await wrapper.setData({ open: true })
    await nextTick()
    await nextTick()

    press('Escape')
    await nextTick()

    expect(document.activeElement).toBe(opener)
  })

  it('restores focus to the opener after a scrim click', async () => {
    const wrapper = open(undefined, false, true)
    const opener = document.querySelector<HTMLElement>('#opener')
    opener?.focus()
    await wrapper.setData({ open: true })
    await nextTick()
    await nextTick()

    dialog().parentElement?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    await nextTick()

    expect(document.activeElement).toBe(opener)
  })
})
