import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useProvidersStore } from '@/stores/providers'
import type { ProviderAccountView, ProviderChangeRequest, ProviderRepository, ProviderReviewDetail } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(), connectProvider: vi.fn(), disconnectProvider: vi.fn(),
  listProviderRepositories: vi.fn(), mapProviderRepository: vi.fn(), listProviderChangeRequests: vi.fn(),
  getProviderReview: vi.fn(), loadProviderReviewPage: vi.fn(), submitProviderReview: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const HEAD = 'a'.repeat(40)
const NEXT_HEAD = 'b'.repeat(40)
const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const repository: ProviderRepository = { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true }
function request(number = 7, head = HEAD): ProviderChangeRequest {
  return { id: String(number), number, title: `Review ${number}`, body: 'Description', state: 'open', draft: false, author: 'author',
    sourceBranch: 'topic', targetBranch: 'main', headOid: head, baseOid: null, fromFork: false,
    webUrl: `https://github.com/group/project/pull/${number}`, updatedAt: '2026-09-06T12:00:00Z' }
}
function review(number = 7, head = HEAD): ProviderReviewDetail {
  return { request: request(number, head), files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
    checks: { items: [], nextCursor: null }, statuses: { items: [], nextCursor: null }, actions: ['comment', 'approve', 'requestChanges'], diagnostics: [] }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  commands.listProviderRepositories.mockResolvedValue({ status: 'ok', data: { items: [repository], nextCursor: null } })
  commands.listProviderChangeRequests.mockResolvedValue({ status: 'ok', data: { items: [request()], nextCursor: null } })
  commands.getProviderReview.mockResolvedValue({ status: 'ok', data: review() })
})

async function openedReview() {
  const store = useProvidersStore()
  await store.loadAccounts()
  await store.selectRepository(repository)
  await store.loadReview(7)
  expect(store.requests).toHaveLength(1)
  expect(store.review?.request.number).toBe(7)
  return store
}

describe('provider workflow', () => {
  it('retains only the latest account restoration result and its loading state', async () => {
    const store = useProvidersStore()
    let first!: (value: unknown) => void
    let second!: (value: unknown) => void
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(resolve => { first = resolve }))
    commands.listProviderAccounts.mockImplementationOnce(() => new Promise(resolve => { second = resolve }))
    const older = store.loadAccounts()
    const newer = store.loadAccounts()
    expect(store.accountsLoading).toBe(true)
    const unavailable = { connectionId: account.connectionId, detail: 'Permission denied', canDisconnect: true }
    second({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    await newer
    expect(store.accountsLoading).toBe(false)
    expect(store.unavailable).toEqual([unavailable])
    first({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    await older
    expect(store.accounts).toHaveLength(0)
    expect(store.unavailable).toEqual([unavailable])
    expect(store.accountsLoading).toBe(false)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
  })
  it('refuses review submission for a read-only account without sending IPC', async () => {
    const store = await openedReview()
    store.review = { ...review(), actions: [] }
    store.setDraft('Retained read-only review draft')
    await store.submit()
    expect(commands.submitProviderReview).not.toHaveBeenCalled()
    expect(store.draftBody).toBe('Retained read-only review draft')
    expect(store.error).toContain('permission')
  })

  it.each(['keychain failure', 'profile removal failure', 'IPC rejection'] as const)('reconciles accounts after %s while preserving the disconnect diagnostic', async failure => {
    const store = await openedReview()
    const diagnostic = failure === 'keychain failure' ? 'OS credential store could not remove the API credential'
      : failure === 'profile removal failure' ? 'Credential removed, but profile removal failed; retry disconnect' : 'IPC connection was lost'
    const unavailable = { connectionId: account.connectionId, detail: diagnostic, canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [], unavailable: [unavailable] } })
    if (failure === 'IPC rejection') commands.disconnectProvider.mockRejectedValueOnce(new Error(diagnostic))
    else commands.disconnectProvider.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: diagnostic } })
    await store.disconnect()
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(store.accounts).toEqual([])
    expect(store.accountId).toBeNull()
    expect(store.review).toBeNull()
    expect(store.unavailable).toEqual([unavailable])
    expect(store.error).toBe(diagnostic)
    expect(store.busy).toBe(false)
  })

  it('keeps usable saved accounts visible alongside credential restoration failures', async () => {
    const store = useProvidersStore()
    const unavailable = { connectionId: 'gitlab|https://gitlab.com:443/api/v4|2', detail: 'API credential is not connected', canDisconnect: true }
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [unavailable] } })
    await store.loadAccounts()
    expect(store.accounts).toHaveLength(1)
    expect(store.unavailable).toEqual([unavailable])
    expect(store.repositories).toHaveLength(1)
    commands.disconnectProvider.mockResolvedValue({ status: 'ok', data: null })
    await store.disconnect(unavailable.connectionId)
    expect(commands.disconnectProvider).toHaveBeenCalledWith(unavailable.connectionId)
    expect(store.accounts).toHaveLength(1)
    expect(store.unavailable).toHaveLength(0)
  })

  it('loads real account and repository results and never stores access tokens in Pinia', async () => {
    const store = useProvidersStore()
    commands.connectProvider.mockResolvedValue({ status: 'ok', data: account })
    const token = 'fixture-token-not-a-live-secret'
    expect(await store.connect({ kind: 'gitHub', deployment: 'cloud', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com',
      token, tokenKind: 'personalAccess', proxy: null, trustedRootPem: null })).toBe(true)
    expect(commands.connectProvider).toHaveBeenCalledTimes(1)
    expect(store.accounts).toHaveLength(1)
    expect(store.repositories).toHaveLength(1)
    expect(JSON.stringify(store.$state)).not.toContain(token)
  })

  it('maps a repository through IPC and uses the returned stable remote identity', async () => {
    const store = useProvidersStore()
    await store.loadAccounts()
    const renamed = { ...repository, fullPath: 'renamed/project' }
    commands.mapProviderRepository.mockResolvedValue({ status: 'ok', data: renamed })
    await store.mapRepository('renamed/project')
    expect(commands.mapProviderRepository).toHaveBeenCalledWith(account.connectionId, 'renamed/project')
    expect(commands.listProviderChangeRequests).toHaveBeenCalledWith(renamed, null)
    expect(store.repository?.remoteId).toBe('42')
    expect(store.requests).toHaveLength(1)
  })

  it('retains separate drafts for different requests and changed commit heads', async () => {
    const store = await openedReview()
    store.setDraft('Original review draft')
    const originalKey = store.draftKey
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: review(8) })
    await store.loadReview(8)
    expect(store.draftBody).toBe('')
    store.setDraft('Second review draft')
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: review(7, NEXT_HEAD) })
    await store.loadReview(7)
    expect(store.draftBody).toBe('')
    expect(Object.keys(store.drafts)).toHaveLength(2)
    expect(originalKey).not.toBeNull()
    expect(store.drafts[String(originalKey)]).toBe('Original review draft')
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: review(7) })
    await store.loadReview(7)
    expect(store.draftBody).toBe('Original review draft')
  })

  it('submits only the displayed head and clears only the confirmed draft', async () => {
    const store = await openedReview()
    store.setDraft('Review body')
    commands.submitProviderReview.mockResolvedValue({ status: 'ok', data: { confirmed: true, receiptId: 'receipt-1', detail: 'Confirmed' } })
    await store.submit()
    expect(commands.submitProviderReview).toHaveBeenCalledWith({ repository, number: 7, expectedHead: HEAD, action: 'comment', body: 'Review body' })
    expect(store.receipt?.confirmed).toBe(true)
    expect(store.draftBody).toBe('')
  })

  it('retains an uncertain draft and refuses an automatic duplicate submission', async () => {
    const store = await openedReview()
    store.setDraft('Keep this draft')
    commands.submitProviderReview.mockResolvedValue({ status: 'ok', data: { confirmed: false, receiptId: null, detail: 'Timeout after write' } })
    await store.submit()
    await store.submit()
    expect(commands.submitProviderReview).toHaveBeenCalledTimes(1)
    expect(store.receipt?.confirmed).toBe(false)
    expect(store.draftBody).toBe('Keep this draft')
  })

  it('treats an IPC disconnect during submission as uncertain and keeps the draft', async () => {
    const store = await openedReview()
    store.setDraft('Keep this draft')
    commands.submitProviderReview.mockRejectedValue(new Error('IPC disconnected'))
    await store.submit()
    await store.submit()
    expect(commands.submitProviderReview).toHaveBeenCalledTimes(1)
    expect(store.error).toBe('IPC disconnected')
    expect(store.receipt?.confirmed).toBe(false)
    expect(store.draftBody).toBe('Keep this draft')
  })

  it('discards a late review result after another account is selected', async () => {
    const store = await openedReview()
    let resolveReview: ((value: { status: 'ok'; data: ProviderReviewDetail }) => void) | undefined
    commands.getProviderReview.mockImplementation(() => new Promise((resolve) => { resolveReview = resolve }))
    const pending = store.loadReview(9)
    const second = { ...account, connectionId: 'github|account-2', accountId: '2' }
    store.accounts.push(second)
    await store.selectAccount(second.connectionId)
    expect(resolveReview).toBeTypeOf('function')
    if (!resolveReview) throw new Error('Missing deferred review callback')
    resolveReview({ status: 'ok', data: review(9) })
    await pending
    expect(store.accounts).toHaveLength(2)
    expect(store.accountId).toBe(second.connectionId)
    expect(store.review).toBeNull()
    expect(store.busy).toBe(false)
  })

  it('loads more using the current repository, displayed head and server cursor', async () => {
    const store = await openedReview()
    if (!store.review) throw new Error('Missing opened review')
    store.review.comments.nextCursor = 'https://api.github.com/repos/group/project/pulls/7/comments?page=2'
    commands.loadProviderReviewPage.mockResolvedValue({ status: 'ok', data: { kind: 'comments', page: { items: [{ id: 'comment-1',
      author: 'reviewer', body: 'Comment', createdAt: '2026-09-06T12:00:00Z', path: null, line: null, headOid: HEAD, threadId: null, resolved: null }], nextCursor: null } } })
    const cursor = store.review.comments.nextCursor
    await store.loadMore('comments')
    expect(commands.loadProviderReviewPage).toHaveBeenCalledWith(repository, 7, HEAD, 'comments', cursor)
    expect(store.review.comments.items).toHaveLength(1)
    expect(store.review.comments.nextCursor).toBeNull()
  })

  it('surfaces provider permission errors instead of replacing results with fake data', async () => {
    const store = await openedReview()
    commands.listProviderChangeRequests.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Denied scopes' } })
    await store.loadRequests()
    expect(store.error).toBe('Denied scopes')
    expect(store.requests).toHaveLength(1)
  })
})
