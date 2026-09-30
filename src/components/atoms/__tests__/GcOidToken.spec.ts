import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { SUBMODULE_COPY } from '@/constants/submodules'
import { useToastStore } from '@/stores/toasts'

beforeEach(() => {
  setActivePinia(createPinia())
})

describe('GcOidToken', () => {
  it('shows a toast when copying the oid fails', async () => {
    vi.stubGlobal('navigator', { clipboard: { writeText: vi.fn().mockRejectedValue(new Error('denied')) } })
    const wrapper = mount(GcOidToken, { props: { oid: 'b'.repeat(40) } })

    await wrapper.get('[data-ui="oid-token.copy"]').trigger('click')
    await flushPromises()

    expect(useToastStore().items.map(toast => toast.message)).toContain(SUBMODULE_COPY.copyFailed)
    expect(wrapper.text()).not.toContain(SUBMODULE_COPY.copyFailed)
    wrapper.unmount()
    vi.unstubAllGlobals()
  })
})
