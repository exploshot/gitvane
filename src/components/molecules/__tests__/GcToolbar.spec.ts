import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'

describe('GcToolbar', () => {
  it('renders named slots in order with toolbar semantics', () => {
    const wrapper = mount(GcToolbar, {
      props: { label: 'History tools' },
      slots: {
        start: '<button data-start>History</button>',
        center: '<input data-center>',
        end: '<button data-end>Refresh</button>',
      },
    })
    expect(wrapper.attributes('role')).toBe('toolbar')
    expect(wrapper.attributes('aria-label')).toBe('History tools')
    expect(wrapper.findAll('[data-start], [data-center], [data-end]').map(node => node.attributes('data-start') !== undefined ? 'start' : node.attributes('data-center') !== undefined ? 'center' : 'end')).toEqual(['start', 'center', 'end'])
  })

  it('applies one density and the optional divider', () => {
    const compact = mount(GcToolbar, { props: { label: 'Filters', density: 'compact', bordered: true } })
    expect(compact.classes()).toEqual(expect.arrayContaining(['h-gc-32', 'gap-gc-8', 'px-gc-8', 'gc-toolbar-bordered']))
    const comfortable = mount(GcToolbar, { props: { label: 'Actions' } })
    expect(comfortable.classes()).toEqual(expect.arrayContaining(['h-gc-40', 'gap-gc-12', 'px-gc-12']))
    expect(comfortable.classes()).not.toContain('gc-toolbar-bordered')
    expect(comfortable.find('.gc-toolbar-center').exists()).toBe(false)
  })

  it('uses the shared island for a framed workspace toolbar', () => {
    const wrapper = mount(GcToolbar, { props: { label: 'Workspace', surface: true } })
    expect(wrapper.findComponent(GcSurface).exists()).toBe(true)
    expect(wrapper.attributes('role')).toBe('toolbar')
  })
})
