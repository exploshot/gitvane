import { enableAutoUnmount, mount } from '@vue/test-utils'
import { nextTick } from 'vue'
import { afterEach, describe, expect, it } from 'vitest'
import GcPopover from '@/components/molecules/GcPopover.vue'

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

describe('GcPopover', () => {
  it('renders an island dialog and exposes its DOM element', async () => {
    const wrapper = mount(GcPopover, {
      props: { label: 'Details', focusOnOpen: true },
      slots: { default: '<button type="button">Action</button>' },
      attachTo: document.body,
    })
    await nextTick()
    const panel = document.querySelector<HTMLElement>('section[role="dialog"]')
    expect(panel).not.toBeNull()
    expect(panel?.classList.contains('gc-island')).toBe(true)
    expect(wrapper.emitted('element')?.[0]?.[0]).toBe(panel)
    expect(document.activeElement).toBe(panel)
  })
})
