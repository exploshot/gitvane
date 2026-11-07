import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcMultiplanNearbyPrs from '@/components/molecules/GcMultiplanNearbyPrs.vue'
import { MULTIPLAN_REPOSITORY_COPY } from '@/constants/multiplanRepository'
import { multiplanPr } from '@/tests/support/multiplanFixtures'
import type { MultiplanPr } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: vi.fn(), opening: ref(false) }) }),
}))

const INTERNAL_REPOSITORY_ID = '76a7a2c3d42ac5a1718d3ab8564a982d'

function providerPr(id: string, key: string, overrides: Partial<MultiplanPr> = {}): MultiplanPr {
  const [owner = '', name = ''] = key.slice(0, key.lastIndexOf('#')).split('/')
  return multiplanPr({
    id, key, repositoryId: INTERNAL_REPOSITORY_ID, repository: { owner, name, localPath: null },
    source: { kind: 'provider', identity: { providerAccountId: 'account-1', repositoryRemoteId: 'remote-1', remotePullRequestId: id } },
    ...overrides,
  })
}

function render(prs: MultiplanPr[]) {
  return mount(GcMultiplanNearbyPrs, { props: { prs, pending: false, loaded: true }, global: { plugins: [createPinia()] } })
}

describe('GcMultiplanNearbyPrs', () => {
  it('names each row by provider owner/name and never prints the repository id', async () => {
    const prs = [
      providerPr('pr-a', 'example-org/sample-repo#12', { repositoryState: { kind: 'notOpenedLocally' } }),
      providerPr('pr-b', 'acme/web#3'),
    ]
    const wrapper = render(prs)
    const rows = wrapper.findAll('[data-nearby-id]')
    expect(rows).toHaveLength(prs.length)
    expect(rows.map(row => row.get('[data-ui="multiplan.nearby-repository"]').text())).toEqual(['example-org/sample-repo', 'acme/web'])
    expect(wrapper.text()).not.toContain(INTERNAL_REPOSITORY_ID)
    await wrapper.get('input').setValue('cloud-connector')
    expect(wrapper.findAll('[data-nearby-id]').map(row => row.attributes('data-nearby-id'))).toEqual(['pr-a'])
    await wrapper.get('input').setValue(INTERNAL_REPOSITORY_ID)
    expect(wrapper.findAll('[data-nearby-id]')).toHaveLength(0)
  })

  it('shows the typed reason and a clone action for a repository that is not open locally', () => {
    const wrapper = render([providerPr('pr-a', 'example-org/sample-repo#12', { repositoryState: { kind: 'notOpenedLocally' } })])
    expect(wrapper.get('[data-ui="multiplan.repository-unavailable"]').text()).toBe(MULTIPLAN_REPOSITORY_COPY.notOpenedLocally)
    expect(wrapper.get('[data-ui="multiplan.repository-action"]').text()).toBe(MULTIPLAN_REPOSITORY_COPY.clone)
  })

  it('shows the missing-path reason and an open action', () => {
    const wrapper = render([providerPr('pr-a', 'acme/web#3', { repositoryState: { kind: 'unavailable', reason: 'missing' } })])
    expect(wrapper.get('[data-ui="multiplan.repository-unavailable"]').text()).toBe(MULTIPLAN_REPOSITORY_COPY.missing)
    expect(wrapper.get('[data-ui="multiplan.repository-action"]').text()).toBe(MULTIPLAN_REPOSITORY_COPY.open)
  })
})
