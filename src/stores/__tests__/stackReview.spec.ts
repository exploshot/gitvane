import { createPinia, setActivePinia } from 'pinia'
import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcStackReviewNavigation from '@/components/organisms/GcStackReviewNavigation.vue'
import GcReviewWorkspaceView from '@/components/views/GcReviewWorkspaceView.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { STACK_REVIEW_COPY } from '@/constants/stackReview'
import { REVIEW_REPOSITORY_UNAVAILABLE } from '@/constants/reviewRepository'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useStackReviewStore } from '@/stores/stackReview'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'
import { linearStackFixture, providerBinding, stackEdge, stackNode } from '@/tests/support/stackFixtures'
import type { ProviderReviewDetail, StackNavigationView } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  resolveReviewTabRepository: vi.fn(), resolveReviewPullRequestId: vi.fn(), listStacksForRepository: vi.fn(), getStackNavigationView: vi.fn(),
  getProviderReview: vi.fn(), submitProviderReview: vi.fn(), applyStackRestack: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))
const branches = ['one', 'two', 'three']
function stack() {
  return linearStackFixture({ nodes: branches.map((branch, index) => stackNode(branch, 'a'.repeat(40), {
    providerBinding: providerBinding(index + 1, 'main', { accountId: '1', remoteRepositoryId: '42' }),
  })), edges: [stackEdge('two', 'one', 'a'.repeat(40)), stackEdge('three', 'two', 'a'.repeat(40))] })
}
function detail(number: number): ProviderReviewDetail {
  return { request: { id: String(number), number, title: `Review ${number}`, body: '', state: 'open', draft: false,
    author: 'author', sourceBranch: branches[number - 1], targetBranch: 'main', headOid: String(number).repeat(40),
    baseOid: null, fromFork: false, webUrl: `https://github.com/group/repo/pull/${number}`, updatedAt: '', changedFiles: null },
  files: { items: [{ path: `${number}.ts`, previousPath: null, kind: 'modified', additions: 1, deletions: 0,
    binary: false, patch: `+layer${number}` }], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: ['comment'], diagnostics: [] }
}
function navigation(branch: string): StackNavigationView {
  const index = branches.indexOf(branch)
  return { stackId: stack().id, branchName: branch, position: { index: index + 1, count: branches.length },
    parents: index === 0 ? [] : [{ branchName: branches[index - 1], changeRequestNumber: index }],
    children: index === branches.length - 1 ? [] : [{ branchName: branches[index + 1], changeRequestNumber: index + 2 }], join: null }
}
async function open() {
  const id = useWorkspaceStore().openReviewTab({ connectionId: 'connection', remoteId: '42', fullPath: 'group/repo', number: 1 }, '#1')
  await useReviewTabsStore().load(id)
  return id
}
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  useProvidersStore().accounts = [{ connectionId: 'connection', kind: 'gitHub', deployment: 'cloud', accountId: '1',
    providerAccountId: 'account:1', login: 'user', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null }]
  commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { repoPath: '/repo', localRepositoryId: 'local' } })
  commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
  commands.listStacksForRepository.mockResolvedValue({ status: 'ok', data: { stacks: [stack()], candidates: [], rejected: [], discoveryState: 'available' } })
  commands.getProviderReview.mockImplementation((_repository, number: number) => Promise.resolve({ status: 'ok', data: detail(number) }))
  commands.getStackNavigationView.mockImplementation((_path, _stack, branch: string) => Promise.resolve({ status: 'ok', data: navigation(branch) }))
})
describe('stack review navigation', () => {
  it('classifies repository loss while discovering stacks and loading navigation', async () => {
    const id = await open()
    const store = useStackReviewStore()
    commands.listStacksForRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Grant lost',
    } })
    await store.discover(id)
    expect(store.records[id].repositoryUnavailable).toBe(true)
    expect(store.records[id].error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_UNAVAILABLE)).toHaveLength(1)
    await store.discover(id)
    commands.getStackNavigationView.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository disappeared',
    } })
    await store.associate(id, stack().id)
    expect(store.records[id].repositoryUnavailable).toBe(true)
    expect(store.records[id].error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    const associationFailure = useMessagesStore().items.find(item => item.failure?.kind === 'stack-review')
    expect(associationFailure?.failure?.code).toBe('repository_path_unavailable')
    expect(useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_UNAVAILABLE)).toHaveLength(1)
    commands.getStackNavigationView.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Later transport failure',
    } })
    await store.associate(id, stack().id)
    expect(store.records[id].repositoryUnavailable).toBe(true)
    expect(store.records[id].error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.id).toBe(associationFailure?.id)
    expect(useMessagesStore().items[0]?.failure?.code).toBe('transport')
  })

  it('switches the mounted review diff through a parent or child button', async () => {
    const id = await open(), store = useStackReviewStore()
    await store.discover(id)
    await store.associate(id, stack().id)
    const wrapper = mount(GcReviewWorkspaceView)
    await flushPromises()
    expect(wrapper.getComponent(GcProviderReview).props('detail').files.items[0].path).toBe('1.ts')
    await wrapper.get(`[aria-label="${REVIEW_DIFF_COPY.actions}"]`).trigger('click')
    const target = wrapper.getComponent(GcStackReviewNavigation).findAll('button').find(button => button.text().includes('#2'))
    if (!target) throw new Error('Child navigation button missing')
    await target.trigger('click')
    await flushPromises()
    expect(wrapper.getComponent(GcProviderReview).props('detail').files.items[0].path).toBe('2.ts')
    expect(wrapper.getComponent(GcProviderReview).props('detail').request.headOid).toBe('2'.repeat(40))
    expect(commands.submitProviderReview).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('opens all three actual review diffs and preserves the original draft without submitting', async () => {
    const id = await open(), store = useStackReviewStore(), reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    reviews.setDraft(id, { body: 'Keep this draft' })
    await store.discover(id)
    expect(store.records[id].choices).toHaveLength(1)
    await store.associate(id, stack().id)
    const visited = [reviews.records[id].detail?.files.items[0].path]
    await store.navigate(id, 'two')
    const second = workspace.activeTabId
    if (second === null) throw new Error('Missing second tab')
    visited.push(reviews.records[second].detail?.files.items[0].path)
    await store.navigate(second, 'three')
    const third = workspace.activeTabId
    if (third === null) throw new Error('Missing third tab')
    visited.push(reviews.records[third].detail?.files.items[0].path)
    expect(visited).toEqual(['1.ts', '2.ts', '3.ts'])
    expect(workspace.tabs).toHaveLength(stack().nodes.length)
    expect(reviews.draft(id).body).toBe('Keep this draft')
    expect(commands.getProviderReview).toHaveBeenCalledTimes(workspace.tabs.length)
    expect(commands.submitProviderReview).not.toHaveBeenCalled()
    expect(commands.applyStackRestack).not.toHaveBeenCalled()
  })
  it('refuses cross-account, remote, provider and ambiguous bindings', async () => {
    const id = await open(), store = useStackReviewStore()
    const original = stack()
    const binding = original.nodes[0].providerBinding
    if (binding === null) throw new Error('Missing binding fixture')
    for (const changed of [{ ...binding, accountId: 'other' }, { ...binding, remoteRepositoryId: 'other' },
      { ...binding, provider: 'gitLab' as const }]) {
      const candidate = stack()
      candidate.nodes[0].providerBinding = changed
      commands.listStacksForRepository.mockResolvedValueOnce({ status: 'ok', data: { stacks: [candidate], candidates: [], rejected: [], discoveryState: 'available' } })
      await store.discover(id)
      expect(store.records[id].choices).toHaveLength(0)
    }
    const ambiguous = stack()
    ambiguous.nodes.push({ ...ambiguous.nodes[0] })
    commands.listStacksForRepository.mockResolvedValueOnce({ status: 'ok', data: { stacks: [ambiguous], candidates: [], rejected: [], discoveryState: 'available' } })
    await store.discover(id)
    expect(store.records[id].choices).toHaveLength(0)
    expect(commands.listStacksForRepository).toHaveBeenCalled()
    expect(commands.getStackNavigationView).not.toHaveBeenCalled()
  })
  it('renders primary and secondary join parents and opens the secondary PR', async () => {
    const id = await open(), store = useStackReviewStore()
    await store.discover(id)
    const parents = [{ branchName: 'unbound', changeRequestNumber: null }]
    const secondaryParents = [{ branchName: 'two', changeRequestNumber: 2 }]
    commands.getStackNavigationView.mockResolvedValueOnce({ status: 'ok', data: {
      ...navigation('one'), parents, children: [], join: { secondaryParents, gateOpen: false },
    } })
    await store.associate(id, stack().id)
    const wrapper = mount(GcStackReviewNavigation, { props: { id, disabled: false } })
    expect(wrapper.text()).toContain('Layer 1 of 3')
    expect(useMessagesStore().items.some(item => item.text === STACK_REVIEW_COPY.gateClosed)).toBe(true)
    expect(useMessagesStore().items.filter(item => item.text === STACK_REVIEW_COPY.gateClosed)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(STACK_REVIEW_COPY.gateClosed)
    const links = wrapper.findAll('button').filter(button => button.text().includes(' · '))
    expect(links.length).toBe(parents.length + secondaryParents.length)
    expect(links.length).toBeGreaterThan(1)
    expect(links[0].attributes('disabled')).toBeDefined()
    expect(links[1].text()).toContain('#2 · open')
    await links[1].trigger('click')
    await flushPromises()
    const target = useWorkspaceStore().activeTabId
    if (target === null) throw new Error('Secondary review tab missing')
    expect(useReviewTabsStore().records[target].detail?.files.items[0].path).toBe('2.ts')
    wrapper.unmount()
  })
  it('does not associate cached target details after a failed refresh', async () => {
    const id = await open(), store = useStackReviewStore(), reviews = useReviewTabsStore()
    const target = useWorkspaceStore().openReviewTab(
      { ...reviews.records[id].context, number: 2 }, '#2',
    )
    await reviews.load(target)
    expect(reviews.records[target].detail?.files.items.length).toBeGreaterThan(0)
    await store.discover(id)
    await store.associate(id, stack().id)
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'refresh failed' } })
    await store.navigate(id, 'two')
    expect(reviews.records[target].error).toBeNull()
    expect(useToastStore().items.some(item => item.details === 'refresh failed')).toBe(true)
    expect(store.records[target]).toBeUndefined()
  })
  it('does not overwrite a newer target association after an older navigation load finishes', async () => {
    const id = await open(), store = useStackReviewStore(), reviews = useReviewTabsStore()
    const target = useWorkspaceStore().openReviewTab(
      { ...reviews.records[id].context, number: 2 }, '#2',
    )
    await reviews.load(target)
    await store.discover(id)
    await store.associate(id, stack().id)
    let complete!: (value: unknown) => void
    commands.getProviderReview.mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
    const pending = store.navigate(id, 'two')
    await store.discover(target)
    await store.associate(target, stack().id)
    const association = store.records[target]
    const generation = association.generation
    complete({ status: 'ok', data: detail(2) })
    await pending
    expect(store.records[target]).toBe(association)
    expect(store.records[target].generation).toBe(generation)
    expect(store.records[target].navigation?.branchName).toBe('two')
  })
  it('keeps newer navigation when an earlier response completes and refuses wrong-branch payloads', async () => {
    const id = await open(), store = useStackReviewStore()
    await store.discover(id)
    let complete!: (value: unknown) => void
    commands.getStackNavigationView.mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
    const stale = store.associate(id, stack().id)
    await store.associate(id, stack().id)
    complete({ status: 'ok', data: navigation('two') })
    await stale
    expect(store.records[id].navigation?.branchName).toBe('one')
    commands.getStackNavigationView.mockResolvedValueOnce({ status: 'ok', data: navigation('two') })
    await store.associate(id, stack().id)
    expect(store.records[id].navigation).toBeNull()
    expect(store.records[id].error).not.toBeNull()
    await flushPromises()
  })

  it('drops late navigation results and failures after the review tab closes', async () => {
    const workspace = useWorkspaceStore()
    const store = useStackReviewStore()
    for (const response of [
      { status: 'ok', data: navigation('one') },
      { status: 'error', error: { code: 'transport', message: 'Navigation failed' } },
    ]) {
      const id = await open()
      await store.discover(id)
      let finish!: (value: typeof response) => void
      commands.getStackNavigationView.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))

      const pending = store.associate(id, stack().id)
      workspace.closeTab(id)
      finish(response)

      await expect(pending).resolves.toBeUndefined()
      expect(store.records[id].navigation).toBeNull()
      expect(useMessagesStore().items).toHaveLength(0)
    }
  })
})
