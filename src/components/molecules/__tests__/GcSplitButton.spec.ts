import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it } from 'vitest'

import GcSplitButton from '@/components/molecules/GcSplitButton.vue'

enableAutoUnmount(afterEach)

const props = { label: 'Fetch', icon: 'refresh' as const, chevronLabel: 'Fetch options', primaryUi: 'split.primary', chevronUi: 'split.chevron' }

it('emits primary from the main segment and chevron from the options segment independently', async () => {
  const wrapper = mount(GcSplitButton, { props })
  await wrapper.get('[data-ui="split.primary"]').trigger('click')
  expect(wrapper.emitted('primary')).toHaveLength(1)
  expect(wrapper.emitted('chevron')).toBeUndefined()
  await wrapper.get('[data-ui="split.chevron"]').trigger('click')
  expect(wrapper.emitted('chevron')).toHaveLength(1)
  expect(wrapper.emitted('primary')).toHaveLength(1)
})

it('labels the chevron and reports its expanded state and controlled panel', () => {
  const wrapper = mount(GcSplitButton, { props: { ...props, chevronExpanded: true, controls: 'panel-id' } })
  const chevron = wrapper.get('[data-ui="split.chevron"]')
  expect(chevron.attributes('aria-label')).toBe(props.chevronLabel)
  expect(chevron.attributes('aria-expanded')).toBe('true')
  expect(chevron.attributes('aria-controls')).toBe('panel-id')
})

it('disables each segment on its own', () => {
  const wrapper = mount(GcSplitButton, { props: { ...props, disabled: true } })
  expect(wrapper.get('[data-ui="split.primary"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="split.chevron"]').attributes('disabled')).toBeUndefined()
})

it('renders the chevron as a menu trigger when a menu is provided', async () => {
  const wrapper = mount(GcSplitButton, { props, slots: { menu: '<button type="button" role="menuitem" data-ui="split.item">Item</button>' }, attachTo: document.body })
  await wrapper.get('[data-ui="split.chevron"] button').trigger('click')
  await flushPromises()
  expect(document.querySelector('[data-ui="menu-button.panel"] [data-ui="split.item"]')).not.toBeNull()
  expect(wrapper.get('[data-ui="split.chevron"] button').attributes('aria-label')).toBe(props.chevronLabel)
})
