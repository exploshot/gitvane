import { enableAutoUnmount, mount } from '@vue/test-utils'
import { nextTick } from 'vue'
import { afterEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import GcKeyboardShortcutsModal from '@/components/organisms/GcKeyboardShortcutsModal.vue'
import { KEYBOARD_SHORTCUTS, KEYBOARD_SHORTCUTS_COPY } from '@/constants/keyboardShortcuts'

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

function mountModal(open: boolean) {
  setActivePinia(createPinia())
  return mount(GcKeyboardShortcutsModal, { props: { open }, global: { stubs: { teleport: true } } })
}

function mountModalTeleported(open: boolean) {
  setActivePinia(createPinia())
  return mount(GcKeyboardShortcutsModal, { props: { open }, attachTo: document.body })
}

describe('GcKeyboardShortcutsModal', () => {
  it('does not render when closed', () => {
    const wrapper = mountModal(false)
    expect(wrapper.find('[data-ui="keyboard-shortcuts.body"]').exists()).toBe(false)
  })

  it('lists every registered shortcut when open and unfiltered', () => {
    const wrapper = mountModal(true)
    expect(wrapper.findAll('[data-ui="keyboard-shortcuts.row"]')).toHaveLength(KEYBOARD_SHORTCUTS.length)
  })

  it('narrows the visible rows to those matching the filter text', async () => {
    const wrapper = mountModal(true)
    const filter = wrapper.get('[data-ui="keyboard-shortcuts.filter"]')
    await filter.setValue('settings')
    const rows = wrapper.findAll('[data-ui="keyboard-shortcuts.row"]')
    expect(rows).toHaveLength(1)
    expect(rows[0]!.text()).toContain('Open Settings')
  })

  it('shows the empty state and no groups when the filter matches nothing', async () => {
    const wrapper = mountModal(true)
    await wrapper.get('[data-ui="keyboard-shortcuts.filter"]').setValue('this matches nothing at all')
    expect(wrapper.findAll('[data-ui="keyboard-shortcuts.row"]')).toHaveLength(0)
    expect(wrapper.get('[data-ui="keyboard-shortcuts.empty"]').text()).toBe(KEYBOARD_SHORTCUTS_COPY.noMatches)
  })

  it('emits close when Escape is pressed inside the dialog', async () => {
    const wrapper = mountModalTeleported(true)
    await nextTick()
    const dialogElement = document.body.querySelector<HTMLElement>('[role="dialog"]')
    if (dialogElement === null) throw new Error('dialog is not rendered')
    dialogElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await nextTick()
    expect(wrapper.emitted('close')).toHaveLength(1)
  })

  it('emits close when the modal close button is clicked', async () => {
    const wrapper = mountModal(true)
    await wrapper.get('[data-modal-close]').trigger('click')
    expect(wrapper.emitted('close')).toHaveLength(1)
  })
})
