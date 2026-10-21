import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { useIssueHoverStore } from '@/stores/issueHover'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderChangeRequest, ProviderCheckPage, ProviderIssue, ProviderRepository } from '@/types/generated/bindings'

const repository: ProviderRepository = { connectionId: 'github', remoteId: '42', fullPath: 'owner/repo',
  webUrl: 'https://github.com/owner/repo', canWrite: false }
const active = () => true
const controller = new AbortController()

beforeEach(() => { setActivePinia(createPinia()); vi.restoreAllMocks() })

it('publishes one message when a numeric reference has no provider target', async () => {
  const store = useIssueHoverStore()
  const reference = { connectionId: 'github', issueId: '#2' }
  const first = await store.lookup(reference, null, '/repo', controller.signal, active, 'repository')
  const second = await store.lookup(reference, null, '/repo', controller.signal, active, 'repository')
  expect([first.kind, second.kind]).toEqual(['unavailable', 'unavailable'])
  const failures = useMessagesStore().items.filter(item => item.failure?.kind === 'issues')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.count).toBe(1)
  expect(failures[0]?.action?.label).toBeUndefined()
})

it.each([
  ['#2', false, 'issue', 'provider'],
  ['#2', false, 'pullRequest', 'pullRequest'],
  ['!2', true, 'pullRequest', 'pullRequest'],
] as const)('routes %s to a typed %s outcome', async (issueId, mergeRequest, kind, expected) => {
  const issue: ProviderIssue = { number: 2, id: '2', title: 'Fix', author: 'alice', state: 'open', assignee: null,
    assignees: [], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/2',
    updatedAtMillis: null, description: null, commentCount: null }
  const request: ProviderChangeRequest = { id: '2', number: 2, title: 'Pull', body: '', state: 'open', draft: false,
    author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/2', updatedAt: '' }
  const page: ProviderCheckPage = { items: [], nextCursor: null, diagnostics: [] }
  const read = vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok', data: kind === 'issue'
    ? { kind, issue } : { kind, request, checks: page, statuses: page, reviewDecision: 'reviewRequired', diagnostics: [] } })
  const result = await useIssueHoverStore().lookup({ connectionId: 'github', issueId }, repository,
    '/repo', controller.signal, active, 'repository')
  expect(read).toHaveBeenCalledWith(repository, 2, mergeRequest)
  expect(result.kind).toBe(expected)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('rejects a pull detail for a different number and publishes the failure', async () => {
  const request: ProviderChangeRequest = { id: '3', number: 3, title: 'Wrong pull', body: '', state: 'open', draft: false,
    author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/3', updatedAt: '' }
  const page: ProviderCheckPage = { items: [], nextCursor: null, diagnostics: [] }
  vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok', data: {
    kind: 'pullRequest', request, checks: page, statuses: page, reviewDecision: null, diagnostics: [] } })
  const result = await useIssueHoverStore().lookup({ connectionId: 'github', issueId: '#2' }, repository,
    '/repo', controller.signal, active, 'repository')
  expect(result.kind).toBe('unavailable')
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(1)
})

it('keeps the pull request visible when check facts fail and reports that failure centrally', async () => {
  const request: ProviderChangeRequest = { id: '2', number: 2, title: 'Pull', body: '', state: 'open', draft: false,
    author: 'alice', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/2', updatedAt: '' }
  vi.spyOn(useProvidersStore(), 'getReference').mockResolvedValue({ status: 'ok', data: {
    kind: 'pullRequest', request, checks: null, statuses: null, reviewDecision: null,
    diagnostics: [{ kind: 'checks', message: 'Provider check read failed' }] } })
  const result = await useIssueHoverStore().lookup({ connectionId: 'github', issueId: '#2' }, repository,
    '/repo', controller.signal, active, 'repository')
  expect(result.kind).toBe('pullRequest')
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(1)
})

it.each([
  { kind: 'notFound', connectionId: 'tracker', issueId: 'NGG-2' },
  { kind: 'signInRequired', connectionId: 'tracker', issueId: 'NGG-2' },
  { kind: 'unavailable', connectionId: 'tracker', issueId: 'NGG-2', reason: 'network' as const },
] as const)('publishes one retriable message for %s', value => {
  const store = useIssueHoverStore()
  const retry = vi.fn(async () => undefined)
  store.outcome('/repo', 'context', value, retry)
  store.outcome('/repo', 'context', value, retry)
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]?.count).toBe(1)
  expect(messages[0]?.action?.run).toBe(retry)
})
