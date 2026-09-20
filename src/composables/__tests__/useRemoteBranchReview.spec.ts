import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'

const api = vi.hoisted(() => ({ resolveRemoteBranchReview: vi.fn() }))
vi.mock('@/api/remoteBranchReview', async () => ({
  ...await vi.importActual<typeof import('@/api/remoteBranchReview')>('@/api/remoteBranchReview'),
  resolveRemoteBranchReview: api.resolveRemoteBranchReview,
}))

import { useRemoteBranchReview } from '@/composables/useRemoteBranchReview'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { BranchRef, ProviderAccountView } from '@/types/generated/bindings'

const account: ProviderAccountView = {
  connectionId: 'github|one', kind: 'gitHub', deployment: 'cloud', accountId: 'one', login: 'ada',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null,
  providerAccountId: 'provider-account:one',
}

const UNAVAILABLE_OUTCOMES = [
  ['invalidRemoteReference', 'The selected reference is not a remote branch.'],
  ['missingSelectedRemote', 'The selected remote is no longer configured.'],
  ['staleExpectedOid', 'The selected remote branch changed. Open the menu again.'],
  ['unrecognizedSelectedRemote', 'The selected remote is not connected to a provider.'],
  ['disconnectedAccount', 'The provider account is disconnected.'],
  ['providerRepositoryNotCached', 'The provider repository is not available.'],
  ['repositoryNotLinked', 'This repository is not linked to the selected provider remote.'],
  ['ambiguousProviderRepository', 'The selected provider repository is ambiguous.'],
  ['noMatchingOpenPullRequest', 'No open pull request matches this remote branch.'],
  ['ambiguousMatchingPullRequests', 'More than one pull request matches this remote branch.'],
  ['forkPullRequest', 'Fork pull requests are not available from this menu.'],
  ['invalidInventoryCursor', 'The provider returned an invalid pull request inventory.'],
  ['repeatedInventoryCursor', 'The provider returned a repeated pull request inventory page.'],
  ['inventoryTruncated', 'The provider pull request inventory is incomplete.'],
] as const

function branch(oid = 'a'.repeat(40), remote = 'origin/topic'): BranchRef {
  return {
    name: remote, fullName: `refs/remotes/${remote}`, kind: 'remoteBranch', targetSha: oid,
    isHead: false, upstream: null, ahead: 0, behind: 0,
  }
}

async function settle(): Promise<void> {
  await nextTick()
  await nextTick()
}

function fixture() {
  setActivePinia(createPinia())
  const repository = useRepositoryStore()
  repository.repoPath = '/repo'
  const providers = useProvidersStore()
  providers.accounts = [account]
  const selected = ref(branch())
  const scope = effectScope()
  const consumer = scope.run(() => useRemoteBranchReview(selected))
  if (consumer === undefined) throw new Error('Failed to create remote branch review consumer')
  return { consumer, providers, repository, scope, selected }
}

beforeEach(() => { vi.resetAllMocks() })
afterEach(() => { vi.restoreAllMocks() })

describe('useRemoteBranchReview', () => {
  it.each(UNAVAILABLE_OUTCOMES)('keeps View pull request unavailable for %s', async (reason, copy) => {
    api.resolveRemoteBranchReview.mockResolvedValue({ kind: 'unavailable', reason })
    const state = fixture()
    await state.consumer.open()
    expect(state.consumer.state.value).toBe('unavailable')
    expect(state.consumer.unavailable.value).toBe(copy)
    state.scope.stop()
  })

  it('resolves only when a context menu opens and carries the rendered ref and OID fence', async () => {
    api.resolveRemoteBranchReview.mockResolvedValue({ kind: 'unavailable', reason: 'noMatchingOpenPullRequest' })
    const state = fixture()
    expect(api.resolveRemoteBranchReview).not.toHaveBeenCalled()
    await state.consumer.open()
    expect(api.resolveRemoteBranchReview).toHaveBeenCalledWith({
      repoPath: '/repo', remoteRefName: 'refs/remotes/origin/topic', expectedOid: 'a'.repeat(40),
    })
    expect(state.consumer.state.value).toBe('unavailable')
    expect(state.consumer.unavailable.value).toBe('No open pull request matches this remote branch.')
    state.scope.stop()
  })

  it('clears a late resolution after close and accepts only the reopened lookup', async () => {
    let resolveFirst!: (value: { kind: 'resolved'; review: { connectionId: string; remoteId: string; fullPath: string; number: number } }) => void
    const first = new Promise<{ kind: 'resolved'; review: { connectionId: string; remoteId: string; fullPath: string; number: number } }>(resolve => { resolveFirst = resolve })
    api.resolveRemoteBranchReview.mockReturnValueOnce(first)
      .mockResolvedValueOnce({ kind: 'unavailable', reason: 'staleExpectedOid' })
    const state = fixture()
    void state.consumer.open()
    await settle()
    expect(state.consumer.state.value).toBe('loading')
    state.consumer.close()
    void state.consumer.open()
    await settle()
    resolveFirst({ kind: 'resolved', review: { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 } })
    await settle()
    expect(state.consumer.state.value).toBe('unavailable')
    expect(state.consumer.unavailable.value).toBe('The selected remote branch changed. Open the menu again.')
    state.scope.stop()
  })

  it('keeps the action unavailable when the resolver fails', async () => {
    api.resolveRemoteBranchReview.mockRejectedValue(new Error('Provider transport is unavailable'))
    const state = fixture()
    await state.consumer.open()
    expect(state.consumer.state.value).toBe('error')
    expect(state.consumer.error.value).toBe('Provider transport is unavailable')
    state.scope.stop()
  })

  it('invalidates a lookup when the rendered OID, repository, or account population changes', async () => {
    let resolve!: (value: { kind: 'resolved'; review: { connectionId: string; remoteId: string; fullPath: string; number: number } }) => void
    api.resolveRemoteBranchReview.mockReturnValue(new Promise(value => { resolve = value }))
    const state = fixture()
    void state.consumer.open()
    await settle()
    state.selected.value = branch('b'.repeat(40))
    await settle()
    expect(state.consumer.state.value).toBe('idle')
    resolve({ kind: 'resolved', review: { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 } })
    await settle()
    expect(state.consumer.state.value).toBe('idle')
    state.repository.repoPath = '/other'
    state.providers.accounts = []
    await settle()
    expect(state.consumer.state.value).toBe('idle')
    state.scope.stop()
  })

  it('clears a late result when the rendered remote reference changes', async () => {
    let resolve!: (value: { kind: 'resolved'; review: { connectionId: string; remoteId: string; fullPath: string; number: number } }) => void
    api.resolveRemoteBranchReview.mockReturnValue(new Promise(value => { resolve = value }))
    const state = fixture()
    void state.consumer.open()
    await settle()
    state.selected.value = branch('a'.repeat(40), 'upstream/topic')
    await settle()
    resolve({ kind: 'resolved', review: { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 } })
    await settle()
    expect(state.consumer.state.value).toBe('idle')
    expect(state.consumer.unavailable.value).toBeNull()
    state.scope.stop()
  })

  it('does not open an old ready review after its returned connection disappears', async () => {
    api.resolveRemoteBranchReview.mockResolvedValue({
      kind: 'resolved', review: { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 },
    })
    const state = fixture()
    const workspace = useWorkspaceStore()
    const openReviewTab = vi.spyOn(workspace, 'openReviewTab')
    await state.consumer.open()
    expect(state.consumer.state.value).toBe('ready')
    state.providers.accounts = []
    await settle()
    state.consumer.openReview()
    expect(openReviewTab).not.toHaveBeenCalled()
    expect(state.consumer.state.value).toBe('unavailable')
    state.scope.stop()
  })

  it('does not open an old ready review after its returned connection is replaced', async () => {
    api.resolveRemoteBranchReview.mockResolvedValue({
      kind: 'resolved', review: { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 },
    })
    const state = fixture()
    const workspace = useWorkspaceStore()
    const openReviewTab = vi.spyOn(workspace, 'openReviewTab')
    await state.consumer.open()
    expect(state.consumer.state.value).toBe('ready')
    state.providers.accounts = [{ ...account, connectionId: 'github|replacement' }]
    await settle()
    state.consumer.openReview()
    expect(openReviewTab).not.toHaveBeenCalled()
    expect(state.consumer.state.value).toBe('unavailable')
    state.scope.stop()
  })
})
