import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'

import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { SUBMODULE_COPY } from '@/constants/submodules'

describe('GcOidToken', () => {
  it('reports a copy failure to its owner', async () => {
    vi.stubGlobal('navigator', { clipboard: { writeText: vi.fn().mockRejectedValue(new Error('denied')) } })
    const wrapper = mount(GcOidToken, { props: { oid: 'b'.repeat(40) } })

    await wrapper.get('[data-ui="oid-token.copy"]').trigger('click')
    await flushPromises()

    expect(wrapper.emitted('copyError')).toHaveLength(1)
    expect(wrapper.text()).not.toContain(SUBMODULE_COPY.copyFailed)
    wrapper.unmount()
    vi.unstubAllGlobals()
  })
})
