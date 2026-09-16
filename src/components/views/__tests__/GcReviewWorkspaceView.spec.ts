import { createPinia, getActivePinia, setActivePinia } from 'pinia'
import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcIsland from '@/components/atoms/GcIsland.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import GcReviewWorkspaceView from '@/components/views/GcReviewWorkspaceView.vue'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ProviderAccountView, ProviderChangeRequest, ProviderRepository, ProviderReviewDetail } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getProviderReview: vi.fn(), loadProviderReviewPage: vi.fn(), submitProviderReview: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const HEAD = 'a'.repeat(40)
const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const repository: ProviderRepository = { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true }

function request(): ProviderChangeRequest {
  return { id: '7', number: 7, title: 'Review 7', body: 'Description', state: 'open', draft: false, author: 'author',
    sourceBranch: 'topic', targetBranch: 'main', headOid: HEAD, baseOid: null, fromFork: false,
    webUrl: 'https://github.com/group/project/pull/7', updatedAt: '2026-09-06T12:00:00Z' }
}
function review(): ProviderReviewDetail {
  return { request: request(), files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
    checks: { items: [], nextCursor: null }, statuses: { items: [], nextCursor: null }, actions: ['comment', 'approve', 'requestChanges'], diagnostics: [] }
}

function openReviewWorkspace(): string {
  return useWorkspaceStore().openReviewTab(
    { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 7 },
    '#7 Review 7',
  )
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  useProvidersStore().accounts = [account]
  commands.getProviderReview.mockResolvedValue({ status: 'ok', data: review() })
})

describe('GcReviewWorkspaceView', () => {
  it('mounts the shared toolbar island and shows the branch comparison badge once the review loads', async () => {
    openReviewWorkspace()
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    const toolbar = wrapper.getComponent(GcWorkspaceToolbar)
    expect(toolbar.classes()).toContain('gc-island')
    expect(wrapper.get('.branches').text()).toBe('topic → main')
    wrapper.unmount()
  })

  it('renders the toolbar and files-section islands, and drops the file/diff islands outside that section', async () => {
    const id = openReviewWorkspace()
    const reviews = useReviewTabsStore()
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(reviews.records[id]?.section).toBe('files')
    const filesIslands = wrapper.findAllComponents(GcIsland)
    expect(filesIslands.length).toBeGreaterThan(0)
    expect(filesIslands).toHaveLength(3)

    wrapper.getComponent(GcProviderReview).vm.showSection('comments')
    await flushPromises()
    expect(reviews.records[id]?.section).toBe('comments')
    expect(wrapper.findAllComponents(GcIsland)).toHaveLength(1)
    wrapper.unmount()
  })
})
