import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { defineComponent, h, nextTick } from 'vue'
import { afterEach, describe, expect, it, vi } from 'vitest'

import GcModal from '@/components/atoms/GcModal.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import { menuItem } from '@/constants/contextMenu'
import { LAYER } from '@/constants/layers'
import { MODAL_LAYER } from '@/constants/modal'
import { SELECT_GEOMETRY, SELECT_UI_SUFFIX } from '@/constants/select'
import { selectOptions, selectPopup } from '@/tests/selectControl'

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

const options = [
  { value: 'alpha', label: 'Alpha' },
  { value: 'apricot', label: 'Apricot' },
  { value: 'blocked', label: 'Blocked' },
  { value: 'cedar', label: 'Cedar' },
]

function mountSelect(props: Record<string, unknown> = {}) {
  return mount(GcSelect, { props: { modelValue: 'alpha', label: 'Pick', options, ...props }, attachTo: document.body })
}

async function press(wrapper: ReturnType<typeof mountSelect>, key: string): Promise<void> {
  await wrapper.get('[role="combobox"]').trigger('keydown', { key })
  await nextTick()
}

describe('GcSelect listbox', () => {
  it('exposes combobox, listbox and option roles with selection state', async () => {
    const wrapper = mountSelect({ modelValue: 'apricot' })
    const trigger = wrapper.get('[role="combobox"]')
    expect(trigger.attributes('aria-haspopup')).toBe('listbox')
    expect(trigger.attributes('aria-expanded')).toBe('false')
    expect(trigger.attributes('aria-label')).toBe('Pick')
    expect(trigger.text()).toContain('Apricot')
    expect(selectPopup()).toBeNull()
    await trigger.trigger('click')
    await nextTick()
    expect(trigger.attributes('aria-expanded')).toBe('true')
    const listbox = document.body.querySelector('[role="listbox"]')
    expect(listbox).not.toBeNull()
    expect(trigger.attributes('aria-controls')).toBe(listbox?.id)
    const rendered = selectOptions()
    expect(rendered).toHaveLength(options.length)
    expect(rendered.map(option => option.getAttribute('aria-selected'))).toEqual(['false', 'true', 'false', 'false'])
    expect(trigger.attributes('aria-activedescendant')).toBe(rendered[1]?.id)
  })

  it('moves the active option with arrows, Home and End and skips disabled options', async () => {
    const wrapper = mountSelect({ options: options.map(option => option.value === 'blocked' ? { ...option, disabled: true } : option) })
    const trigger = wrapper.get('[role="combobox"]')
    await press(wrapper, 'ArrowDown')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[0]?.id)
    await press(wrapper, 'ArrowDown')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[1]?.id)
    await press(wrapper, 'ArrowDown')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[3]?.id)
    await press(wrapper, 'ArrowDown')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[3]?.id)
    await press(wrapper, 'Home')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[0]?.id)
    await press(wrapper, 'End')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[3]?.id)
    await press(wrapper, 'ArrowUp')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[1]?.id)
    expect(selectOptions()[2]?.getAttribute('aria-disabled')).toBe('true')
  })

  it('selects the active option with Enter and with Space and closes', async () => {
    const wrapper = mountSelect()
    await press(wrapper, 'ArrowDown')
    await press(wrapper, 'ArrowDown')
    await press(wrapper, 'Enter')
    expect(wrapper.emitted('update:modelValue')).toEqual([['apricot']])
    expect(selectPopup()).toBeNull()
    await wrapper.setProps({ modelValue: 'apricot' })
    await press(wrapper, ' ')
    await press(wrapper, 'End')
    await press(wrapper, ' ')
    expect(wrapper.emitted('update:modelValue')).toEqual([['apricot'], ['cedar']])
    expect(wrapper.get('[role="combobox"]').attributes('aria-expanded')).toBe('false')
  })

  it('selects by typeahead and cycles repeated characters', async () => {
    const wrapper = mountSelect({ modelValue: 'cedar' })
    const trigger = wrapper.get('[role="combobox"]')
    await press(wrapper, 'a')
    expect(trigger.attributes('aria-expanded')).toBe('true')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[0]?.id)
    await press(wrapper, 'p')
    expect(trigger.attributes('aria-activedescendant')).toBe(selectOptions()[1]?.id)
    await press(wrapper, 'Enter')
    expect(wrapper.emitted('update:modelValue')).toEqual([['apricot']])
  })

  it('closes on Escape and keeps focus on the trigger, and closes on Tab', async () => {
    const wrapper = mountSelect()
    const trigger = wrapper.get('[role="combobox"]')
    ;(trigger.element as HTMLElement).focus()
    await press(wrapper, 'ArrowDown')
    expect(selectPopup()).not.toBeNull()
    await press(wrapper, 'Escape')
    expect(selectPopup()).toBeNull()
    expect(document.activeElement).toBe(trigger.element)
    await press(wrapper, 'ArrowDown')
    await press(wrapper, 'Tab')
    expect(selectPopup()).toBeNull()
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
  })

  it('does not close an enclosing handler on Escape unless the listbox was open', async () => {
    let escapes = 0
    const Host = defineComponent({
      render: () => h('div', { onKeydown: (event: KeyboardEvent) => { if (event.key === 'Escape') escapes += 1 } }, [h(GcSelect, { modelValue: 'alpha', label: 'Pick', options })]),
    })
    const wrapper = mount(Host, { attachTo: document.body })
    const trigger = wrapper.get('[role="combobox"]')
    await trigger.trigger('keydown', { key: 'ArrowDown' })
    await trigger.trigger('keydown', { key: 'Escape' })
    expect(escapes).toBe(0)
    await trigger.trigger('keydown', { key: 'Escape' })
    expect(escapes).toBe(1)
  })

  it('selects an option on click and ignores disabled options', async () => {
    const wrapper = mountSelect({ options: options.map(option => option.value === 'blocked' ? { ...option, disabled: true } : option) })
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    selectOptions()[2]?.click()
    await nextTick()
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    expect(selectPopup()).not.toBeNull()
    optionWithValue('cedar').click()
    await nextTick()
    expect(wrapper.emitted('update:modelValue')).toEqual([['cedar']])
    expect(selectPopup()).toBeNull()
  })

  it('stays closed and inert while disabled', async () => {
    const wrapper = mountSelect({ disabled: true })
    const trigger = wrapper.get('[role="combobox"]')
    expect(trigger.attributes('aria-disabled')).toBe('true')
    await trigger.trigger('click')
    await press(wrapper, 'ArrowDown')
    expect(selectPopup()).toBeNull()
    expect(trigger.attributes('aria-expanded')).toBe('false')
    expect((wrapper.get('select').element as HTMLSelectElement).disabled).toBe(true)
  })

  it('reads slot option children as choices', async () => {
    const wrapper = mount(GcSelect, {
      props: { modelValue: 'b', label: 'Slot' },
      slots: { default: '<option value="a">Aye</option><option value="b">Bee</option><option value="c" disabled>Sea</option>' },
      attachTo: document.body,
    })
    expect(wrapper.get('[role="combobox"]').text()).toContain('Bee')
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    expect(selectOptions().map(option => option.textContent?.trim())).toEqual(['Aye', 'Bee', 'Sea'])
    expect(selectOptions()[2]?.getAttribute('aria-disabled')).toBe('true')
  })

  it('keeps the popup open when its own surface is pressed', async () => {
    const wrapper = mountSelect()
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    const popup = selectPopup()
    expect(popup).not.toBeNull()
    const press = new MouseEvent('mousedown', { bubbles: true, cancelable: true })
    popup?.dispatchEvent(press)
    expect(press.defaultPrevented).toBe(true)
    expect(selectPopup()).not.toBeNull()
  })

  it('renders the popup above the modal layer outside the dialog', async () => {
    const Host = defineComponent({
      render: () => h(GcModal, { open: true, title: 'Dialog' }, { default: () => h(GcSelect, { modelValue: 'alpha', label: 'Pick', options }) }),
    })
    const wrapper = mount(Host, { attachTo: document.body })
    await nextTick()
    const trigger = document.body.querySelector<HTMLElement>('[role="combobox"]')
    expect(trigger).not.toBeNull()
    trigger?.click()
    await flushPromises()
    const popup = selectPopup()
    expect(popup).not.toBeNull()
    expect(popup?.style.zIndex).toBe(String(SELECT_GEOMETRY.layer))
    expect(SELECT_GEOMETRY.layer).toBe(LAYER.listbox)
    expect(SELECT_GEOMETRY.layer).toBeGreaterThan(MODAL_LAYER)
    expect(document.body.querySelector('[role="dialog"]')?.contains(popup)).toBe(false)
    wrapper.unmount()
  })
})

const HOST_MENU_SELECTOR = '[data-ui="context-menu"]'
const HOST_POPOVER_SELECTOR = 'section[role="dialog"]'
const PICKED_VALUE = 'cedar'

function pressPointer(target: Element): void {
  target.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, cancelable: true }))
}

function optionWithValue(value: string): HTMLElement {
  const option = selectOptions().find(candidate => candidate.dataset.value === value)
  if (option === undefined) throw new Error(`no select option with value ${value}`)
  return option
}

function hostedSelect(chosen: string[]) {
  return h(GcSelect, { modelValue: 'alpha', label: 'Pick', options, 'onUpdate:modelValue': (value: string) => { chosen.push(value) } })
}

async function openHostedSelect(): Promise<void> {
  document.body.querySelector<HTMLElement>('[role="combobox"]')?.click()
  await flushPromises()
  expect(selectOptions()).toHaveLength(options.length)
}

describe('GcSelect inside dismissable hosts', () => {
  it('keeps an enclosing popover open when an option is pressed and emits the selection', async () => {
    const chosen: string[] = []
    const closes: boolean[] = []
    const Host = defineComponent({
      render: () => h(GcPopover, { label: 'Filters', onClose: (restore: boolean) => { closes.push(restore) } }, { default: () => hostedSelect(chosen) }),
    })
    mount(Host, { attachTo: document.body })
    await nextTick()
    await openHostedSelect()
    const option = optionWithValue(PICKED_VALUE)
    pressPointer(option)
    await nextTick()
    expect(closes).toEqual([])
    expect(document.body.querySelector(HOST_POPOVER_SELECTOR)).not.toBeNull()
    expect(selectPopup()).not.toBeNull()
    option.click()
    await nextTick()
    expect(chosen).toEqual([PICKED_VALUE])
    expect(closes).toEqual([])
    expect(document.body.querySelector(HOST_POPOVER_SELECTOR)).not.toBeNull()
    expect(selectPopup()).toBeNull()
  })

  it('still closes an enclosing popover on a press outside every owned layer', async () => {
    const closes: boolean[] = []
    const Host = defineComponent({
      render: () => h(GcPopover, { label: 'Filters', onClose: (restore: boolean) => { closes.push(restore) } }, { default: () => hostedSelect([]) }),
    })
    mount(Host, { attachTo: document.body })
    await nextTick()
    await openHostedSelect()
    pressPointer(document.body)
    await nextTick()
    expect(closes).toEqual([false])
  })

  it('keeps an enclosing context menu open when an option is pressed and emits the selection', async () => {
    const chosen: string[] = []
    const closes: string[] = []
    const Host = defineComponent({
      render: () => h(GcContextMenu, { actions: [menuItem('inspect', 'Inspect')], onClose: () => { closes.push('close') } }, { default: () => hostedSelect(chosen) }),
    })
    const wrapper = mount(Host, { attachTo: document.body })
    await wrapper.get('[role="combobox"]').trigger('contextmenu', { clientX: 10, clientY: 10 })
    await nextTick()
    expect(document.body.querySelector(HOST_MENU_SELECTOR)).not.toBeNull()
    await openHostedSelect()
    const option = optionWithValue(PICKED_VALUE)
    pressPointer(option)
    await nextTick()
    expect(closes).toEqual([])
    expect(document.body.querySelector(HOST_MENU_SELECTOR)).not.toBeNull()
    expect(selectPopup()).not.toBeNull()
    option.click()
    await nextTick()
    expect(chosen).toEqual([PICKED_VALUE])
    expect(closes).toEqual([])
    expect(document.body.querySelector(HOST_MENU_SELECTOR)).not.toBeNull()
  })

  it('still closes an enclosing context menu on a press outside every owned layer', async () => {
    const closes: string[] = []
    const Host = defineComponent({
      render: () => h(GcContextMenu, { actions: [menuItem('inspect', 'Inspect')], onClose: () => { closes.push('close') } }, { default: () => hostedSelect([]) }),
    })
    const wrapper = mount(Host, { attachTo: document.body })
    await wrapper.get('[role="combobox"]').trigger('contextmenu', { clientX: 10, clientY: 10 })
    await nextTick()
    await openHostedSelect()
    pressPointer(document.body)
    await nextTick()
    expect(closes).toEqual(['close'])
    expect(document.body.querySelector(HOST_MENU_SELECTOR)).toBeNull()
  })
})

describe('GcListbox scrolling', () => {
  it('scrolls the active option into view for keyboard navigation but not for hover', async () => {
    const scrollIntoView = vi.fn()
    Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoView })
    try {
      const wrapper = mountSelect()
      await wrapper.get('[role="combobox"]').trigger('click')
      await flushPromises()
      expect(selectOptions()).toHaveLength(options.length)
      scrollIntoView.mockClear()
      optionWithValue(PICKED_VALUE).dispatchEvent(new MouseEvent('mouseenter'))
      await flushPromises()
      expect(wrapper.get('[role="combobox"]').attributes('aria-activedescendant')).toBe(optionWithValue(PICKED_VALUE).id)
      expect(scrollIntoView).not.toHaveBeenCalled()
      await press(wrapper, 'ArrowUp')
      await flushPromises()
      expect(scrollIntoView).toHaveBeenCalledTimes(1)
    } finally {
      Reflect.deleteProperty(HTMLElement.prototype, 'scrollIntoView')
    }
  })

  it('puts data-ui on the native select, the themed trigger and the popup', async () => {
    const wrapper = mountSelect({ 'data-ui': 'fixture.select' })
    const trigger = wrapper.get('[role="combobox"]')
    expect(wrapper.get('select').attributes('data-ui')).toBe('fixture.select')
    expect(trigger.attributes('data-ui')).toBe(`fixture.select${SELECT_UI_SUFFIX.trigger}`)
    expect(document.body.querySelectorAll('[data-ui="fixture.select"]')).toHaveLength(1)
    await trigger.trigger('click')
    await nextTick()
    const popups = document.body.querySelectorAll(`[data-ui="fixture.select${SELECT_UI_SUFFIX.popup}"]`)
    expect(popups).toHaveLength(1)
    expect(popups[0]?.querySelectorAll('[role="option"]')).toHaveLength(options.length)
  })

  it('adds no data-ui to the trigger or popup when none is given', async () => {
    const wrapper = mountSelect()
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    expect(selectPopup()).not.toBeNull()
    expect(wrapper.get('[role="combobox"]').attributes('data-ui')).toBeUndefined()
    expect(selectPopup()?.getAttribute('data-ui')).toBeNull()
  })

  it('renders no empty popup name when neither label nor aria-label is given', async () => {
    const wrapper = mountSelect({ label: undefined })
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    const popup = selectPopup()
    expect(popup).not.toBeNull()
    expect(popup?.hasAttribute('aria-labelledby')).toBe(false)
    expect(popup?.querySelectorAll('.sr-only')).toHaveLength(0)
  })

  it('names the popup from the label when one is given', async () => {
    const wrapper = mountSelect()
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    const popup = selectPopup()
    const labelledBy = popup?.getAttribute('aria-labelledby')
    expect(labelledBy).toBeTruthy()
    expect(popup?.querySelector(`#${CSS.escape(labelledBy ?? '')}`)?.textContent).toBe('Pick')
  })

  it('collects slot choices once per render, not once per consumer', async () => {
    const slot = vi.fn(() => [h('option', { value: 'a' }, 'Aye'), h('option', { value: 'b' }, 'Bee')])
    const wrapper = mount(GcSelect, { props: { modelValue: 'b', label: 'Slot' }, slots: { default: slot }, attachTo: document.body })
    expect(slot).toHaveBeenCalledTimes(1)
    await wrapper.get('[role="combobox"]').trigger('click')
    await nextTick()
    expect(selectOptions()).toHaveLength(2)
    expect(slot.mock.calls.length).toBeLessThanOrEqual(2)
  })
})

const LABELLED_PICK = 'cedar'

function labelledSelect(chosen: string[]) {
  return h(GcSelect, { modelValue: 'alpha', label: 'Pick', options, 'onUpdate:modelValue': (value: string) => { chosen.push(value) } })
}

function rendered<E extends Element>(selector: string): E {
  const element = document.body.querySelector<E>(selector)
  if (element === null) throw new Error(`nothing rendered for ${selector}`)
  return element
}

async function clickThroughLabel(): Promise<HTMLElement> {
  const trigger = rendered<HTMLElement>('[role="combobox"]')
  trigger.focus()
  trigger.click()
  rendered<HTMLSelectElement>('select.gc-select-native').focus()
  await flushPromises()
  return trigger
}

describe('GcSelect inside a label', () => {
  it('stays open when label activation focuses the native select', async () => {
    const chosen: string[] = []
    mount(defineComponent({ render: () => h('label', [h('span', 'Pick'), labelledSelect(chosen)]) }), { attachTo: document.body })
    const trigger = await clickThroughLabel()
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(document.activeElement).toBe(trigger)
    optionWithValue(LABELLED_PICK).click()
    await nextTick()
    expect(chosen).toEqual([LABELLED_PICK])
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
  })

  it('opens and chooses inside a form field within an open modal', async () => {
    const chosen: string[] = []
    const Host = defineComponent({
      render: () => h(GcModal, { open: true, title: 'Dialog' }, { default: () => h(GcFormField, { label: 'Tool' }, { default: () => labelledSelect(chosen) }) }),
    })
    mount(Host, { attachTo: document.body })
    await nextTick()
    const trigger = await clickThroughLabel()
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    expect(selectOptions()).toHaveLength(options.length)
    optionWithValue(LABELLED_PICK).click()
    await nextTick()
    expect(chosen).toEqual([LABELLED_PICK])
  })

  it('still closes when focus leaves the component', async () => {
    mount(defineComponent({ render: () => h('div', [h('label', [labelledSelect([])]), h('button', { type: 'button' }, 'Elsewhere')]) }), { attachTo: document.body })
    const trigger = await clickThroughLabel()
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    rendered<HTMLButtonElement>('button').focus()
    await nextTick()
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
  })
})
