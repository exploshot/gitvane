import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcMultiplanPrRow from '@/components/molecules/GcMultiplanPrRow.vue'
import { multiplanPr, multiplanSnapshot } from '@/tests/support/multiplanFixtures'

enableAutoUnmount(afterEach)

vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: vi.fn(), opening: ref(false) }) }),
}))

function render(localPath: string | null) {
  const pr = multiplanPr({ repository: { owner: 'acme', name: 'core', localPath } })
  return mount(GcMultiplanPrRow, { props: { pr, snapshot: multiplanSnapshot(), bucket: 'needsAnswer' }, global: { plugins: [createPinia()] } })
}

describe('GcMultiplanPrRow', () => {
  it('renders owner/name and the local path for a local-source row', () => {
    const wrapper = render('/work/core')
    expect(wrapper.get('[data-ui="multiplan.repository-name"]').text()).toBe('acme/core')
    expect(wrapper.get('[data-ui="multiplan.repository-path"]').text()).toBe('/work/core')
  })

  it('omits the path when it is unknown', () => {
    const wrapper = render(null)
    expect(wrapper.get('[data-ui="multiplan.repository-name"]').text()).toBe('acme/core')
    expect(wrapper.find('[data-ui="multiplan.repository-path"]').exists()).toBe(false)
  })
})
