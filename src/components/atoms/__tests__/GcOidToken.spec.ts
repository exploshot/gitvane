import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'

import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { SHORT_OID_LENGTH } from '@/constants/oid'
import { SUBMODULE_COPY } from '@/constants/submodules'

describe('GcOidToken', () => {
  it('renders inline short and full IDs without a copy control', async () => {
    const oid = 'b'.repeat(40)
    const wrapper = mount(GcOidToken, { props: { oid, mode: 'short' } })
    expect(wrapper.get('[data-ui="oid-token.value"]').text()).toHaveLength(SHORT_OID_LENGTH)
    expect(wrapper.find('[data-ui="oid-token.copy"]').exists()).toBe(false)
    await wrapper.setProps({ mode: 'full' })
    expect(wrapper.get('[data-ui="oid-token.value"]').text()).toBe(oid)
  })

  it('reports a copy failure to its owner', async () => {
    vi.stubGlobal('navigator', { clipboard: { writeText: vi.fn().mockRejectedValue(new Error('denied')) } })
    const wrapper = mount(GcOidToken, { props: { oid: 'b'.repeat(40) } })

    await wrapper.get('[data-ui="oid-token.copy"]').trigger('click')
    await flushPromises()

    expect(wrapper.emitted('copyError')).toHaveLength(1)
    expect(wrapper.emitted('copyError')?.[0]).toEqual(['b'.repeat(40)])
    expect(wrapper.text()).not.toContain(SUBMODULE_COPY.copyFailed)
    wrapper.unmount()
    vi.unstubAllGlobals()
  })

  it('reports the copied OID when the clipboard succeeds', async () => {
    vi.stubGlobal('navigator', { clipboard: { writeText: vi.fn().mockResolvedValue(undefined) } })
    const oid = 'c'.repeat(40)
    const wrapper = mount(GcOidToken, { props: { oid } })

    await wrapper.get('[data-ui="oid-token.copy"]').trigger('click')
    await flushPromises()

    expect(wrapper.emitted('copySuccess')).toEqual([[oid]])
    wrapper.unmount()
    vi.unstubAllGlobals()
  })
})
