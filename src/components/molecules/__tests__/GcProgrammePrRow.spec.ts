import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcProgrammePrRow from '@/components/molecules/GcProgrammePrRow.vue'
import { programmePr, programmeSnapshot } from '@/tests/support/programmeFixtures'

enableAutoUnmount(afterEach)

vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: vi.fn(), opening: ref(false) }) }),
}))

function render(localPath: string | null) {
  const pr = programmePr({ repository: { owner: 'acme', name: 'core', localPath } })
  return mount(GcProgrammePrRow, { props: { pr, snapshot: programmeSnapshot(), bucket: 'needsAnswer' }, global: { plugins: [createPinia()] } })
}

describe('GcProgrammePrRow', () => {
  it('renders owner/name and the local path for a local-source row', () => {
    const wrapper = render('/work/core')
    expect(wrapper.get('[data-ui="programme.repository-name"]').text()).toBe('acme/core')
    expect(wrapper.get('[data-ui="programme.repository-path"]').text()).toBe('/work/core')
  })

  it('omits the path when it is unknown', () => {
    const wrapper = render(null)
    expect(wrapper.get('[data-ui="programme.repository-name"]').text()).toBe('acme/core')
    expect(wrapper.find('[data-ui="programme.repository-path"]').exists()).toBe(false)
  })
})
