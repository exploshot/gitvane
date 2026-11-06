import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcCheckboxList from '@/components/molecules/GcCheckboxList.vue'

const EMPTY_LABEL = 'Nothing here'
const options = [{ id: 'a', label: 'Alpha' }, { id: 'b', label: 'Beta' }, { id: 'c', label: 'Gamma' }]

enableAutoUnmount(afterEach)

function mountList(modelValue: string[], items = options) {
  return mount(GcCheckboxList, { props: { label: 'Repositories', options: items, emptyLabel: EMPTY_LABEL, itemDataUi: 'list.item', modelValue } })
}

describe('GcCheckboxList', () => {
  it('renders one checked-state checkbox per option', () => {
    const wrapper = mountList(['b'])
    const boxes = wrapper.findAll('[data-ui="list.item"]')
    expect(boxes).toHaveLength(options.length)
    expect(boxes.map(box => (box.element as HTMLInputElement).checked)).toEqual([false, true, false])
    expect(wrapper.get('[role="group"]').attributes('aria-label')).toBe('Repositories')
  })

  it('emits the selection with a toggled option added or removed', async () => {
    const wrapper = mountList(['a'])
    await wrapper.get('[data-value="c"]').setValue(true)
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual([['a', 'c']])
    await wrapper.get('[data-value="a"]').setValue(false)
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual([[]])
  })

  it('shows the empty label when there are no options', () => {
    const wrapper = mountList([], [])
    expect(wrapper.findAll('[data-ui="list.item"]')).toHaveLength(0)
    expect(wrapper.text()).toContain(EMPTY_LABEL)
  })
})
