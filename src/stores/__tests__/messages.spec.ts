import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'

import { MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS, MESSAGE_LIMIT } from '@/constants/messages'
import { groupMessageRows, useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { REPOSITORY_PROVIDER_LEASE_BUSY_CODE } from '@/constants/savedPrViews'
import { WORKTREE_COPY, WORKTREE_INSPECTION_MESSAGE_IDENTITY } from '@/constants/worktrees'

beforeEach(() => {
  setActivePinia(createPinia())
  vi.useRealTimers()
})

it.each([IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE, CREDENTIAL_STORE_PENDING_CODE])(
  'drops a typed %s result at the message bridge', code => {
    const messages = useMessagesStore()
    const add = vi.spyOn(messages, 'add')
    messages.add({ key: code, failure: { kind: 'operation', code }, severity: 'error',
      source: 'Operation', text: 'Waiting' })
    expect(add).toHaveBeenCalledOnce()
    expect(messages.items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  },
)

it('keeps a reported busy failure under its unit identity', () => {
  const messages = useMessagesStore()
  messages.add({ key: 'busy-page', failure: { kind: 'review-analysis-page', code: INDEX_BUSY_ERROR_CODE },
    severity: 'error', source: 'Review plan', text: 'Page remained busy',
    action: { label: 'Retry', run: async () => {} } }, { exhaustedTransient: true })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.failure?.code).toBe(INDEX_BUSY_ERROR_CODE)
  expect(messages.items[0]?.action).toBeDefined()
})

it('keeps a warning and a failure for one operation as separate messages', () => {
  const messages = useMessagesStore()
  const identity = { kind: 'pr-sync' as const, subject: 'repository-sync' }
  messages.add({ key: 'repository-sync', identity, severity: 'warning',
    source: 'Pull requests', text: 'Offline cache' })
  messages.add({ key: 'repository-sync', identity, failure: { kind: 'pr-sync', code: 'transport' },
    severity: 'error', source: 'Pull requests', text: 'Sync failed' })
  expect(messages.items).toHaveLength(2)
  expect(messages.items.map(item => item.severity)).toEqual(['warning', 'error'])
  expect(messages.items.map(item => item.count)).toEqual([1, 1])
})

it('updates a stable failure in place without counting or re-toasting it', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const REPEATS = 5
  const identity = { kind: 'pr-inbox-account' as const, subject: 'account:rate-limited' }
  const input = (text: string) => ({ key: 'account', identity, failure: { kind: 'pr-inbox-account', provider: 'github|1' },
    severity: 'error' as const, source: 'Pull requests', text })
  const id = messages.add(input('resumes at 10:00'), { stable: true })
  for (let repeat = 0; repeat < REPEATS; repeat += 1) {
    expect(messages.add(input('resumes at 10:00'), { stable: true })).toBe(id)
  }
  expect(messages.add(input('resumes at 10:30'), { stable: true })).toBe(id)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ id, count: 1, text: 'resumes at 10:30' })
  expect(toasts.items).toHaveLength(1)
  expect(toasts.items[0]?.message).toBe('resumes at 10:30')
})

it('keeps a stable failure to one entry past the dedupe window', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const identity = { kind: 'pr-inbox-account' as const, subject: 'account:rate-limited' }
  const input = { key: 'account', identity, failure: { kind: 'pr-inbox-account', provider: 'github|1' },
    severity: 'error' as const, source: 'Pull requests', text: 'resumes at 10:00' }
  messages.add(input, { stable: true })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS * 2)
  messages.add(input, { stable: true })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
})

it('silently releases a rejected superseded message action', async () => {
  const messages = useMessagesStore()
  const action = vi.fn().mockRejectedValue({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older request was superseded' })
  const id = messages.add({ key: 'retry', severity: 'error', source: 'History', text: 'Retry available',
    action: { label: 'Retry', run: action } })
  expect(id).toBeGreaterThan(0)
  await messages.act(id)
  expect(action).toHaveBeenCalledOnce()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.busy).toBe(false)
  expect(useToastStore().items).toHaveLength(1)
})

it('keeps one keychain failure per account and re-surfaces a repeated account failure', () => {
  const messages = useMessagesStore()
  for (const account of ['one', 'one', 'two']) messages.add({
    key: 'keychain', failure: { kind: 'provider', code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: account },
    severity: 'error', source: 'Provider', text: 'Keychain access is waiting for approval.',
  })
  expect(messages.items).toMatchObject([
    { count: 2, failure: { code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: 'one' } },
    { count: 1, failure: { code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: 'two' } },
  ])
  expect(useToastStore().items).toHaveLength(2)
  expect(new Set(messages.items.map(item => item.id)).size).toBe(2)
  expect(new Set(messages.items.map(item => item.identity.subject)).size).toBe(2)
  messages.clear()
  messages.add({ key: 'again', failure: { kind: 'provider', code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: 'one' },
    severity: 'error', source: 'Provider', text: 'Keychain access is waiting for approval.' })
  expect(messages.items).toHaveLength(1)
})

it('keeps identical coded repository failures separate and repeats only within one repository', () => {
  const messages = useMessagesStore()
  for (const repository of ['/first', '/second', '/first']) messages.add({
    key: 'repository-error', failure: { kind: 'repository-load', code: 'git', repository },
    severity: 'error', source: 'Repository', text: 'History failed',
  })
  expect(messages.items).toHaveLength(2)
  expect(messages.items.map(item => item.failure?.repository)).toEqual(['/second', '/first'])
  expect(messages.items.map(item => item.count)).toEqual([1, 2])
  expect(useToastStore().items).toHaveLength(2)
})

it('coalesces typed Worktrees failures from separate call sites', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const input = { failure: { kind: 'worktree-inspection', code: 'git', repository: '/repo' },
    severity: 'error' as const, source: 'Worktrees', text: 'The repository changed on disk; reopen it.' }
  const first = messages.add({ ...input, key: 'worktrees:sidebar' })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS - 1)
  messages.add({ ...input, key: 'worktrees:manager' })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ id: first, count: 2, source: 'Worktrees' })
  expect(groupMessageRows(messages.items)).toMatchObject([{ count: 2 }])
})

it.each(['warning', 'info'] as const)('groups identical %s rows with distinct keys inside the window', severity => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const input = { severity, source: 'Workspace', text: 'Scan is delayed' }
  messages.add({ ...input, key: 'inspection:sidebar' })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS - 1)
  messages.add({ ...input, key: 'inspection:manager' })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toMatchObject([{ count: 2 }])
  expect(messages.unread[severity]).toBe(1)
})

it('groups unscoped Pull requests failures while resolving only the recovered key', () => {
  const messages = useMessagesStore()
  const common = { failure: { kind: 'pr-inbox-load', repository: '/repo' },
    severity: 'error' as const, source: 'Pull requests', text: 'The request could not be loaded.' }
  messages.add({ ...common, key: 'request:first' })
  messages.add({ ...common, key: 'request:second' })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toMatchObject([{ count: 2 }])
  messages.dismissKey('request:second')
  expect(messages.items).toMatchObject([{ key: 'request:first', count: 1 }])
  expect(useToastStore().items).toHaveLength(1)
})

it('keeps Worktrees failures with different kinds and action labels in separate rows', () => {
  const messages = useMessagesStore()
  const text = 'The repository changed on disk; reopen it.'
  messages.add({ key: 'worktree-inspection:/repo',
    identity: { kind: 'worktree-inspection', subject: '/repo:/worktree' },
    failure: { kind: 'worktree-inspection', code: 'worktree', repository: '/repo' },
    severity: 'error', source: WORKTREE_COPY.heading, text,
    action: { label: WORKTREE_COPY.refresh, run: async () => {} } })
  messages.add({ key: 'worktree-status:/repo',
    failure: { kind: 'worktree-status', code: 'git', repository: '/repo' },
    severity: 'error', source: WORKTREE_COPY.heading, text })
  expect(messages.items).toHaveLength(2)
  const rows = groupMessageRows(messages.items)
  expect(rows).toHaveLength(2)
  expect(messages.unread.error).toBe(2)
})

it('keeps different Pull requests failure kinds in separate rows', () => {
  const messages = useMessagesStore()
  const source = 'Pull requests'
  const text = 'The request could not be loaded.'
  messages.add({ key: 'request:first', identity: { kind: 'pr-inbox-load', subject: 'first' },
    failure: { kind: 'pr-inbox-load', code: 'provider', repository: '/repo' },
    severity: 'error', source, text })
  messages.add({ key: 'request:second', identity: { kind: 'pr-inbox-status-refresh', subject: 'second' },
    failure: { kind: 'pr-inbox-status-refresh', code: 'provider', repository: '/repo' },
    severity: 'error', source, text })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  expect(messages.unread.error).toBe(2)
  messages.dismissIdentity({ kind: 'pr-inbox-load', subject: 'first' },
    { kind: 'pr-inbox-load', repository: '/repo' })
  expect(messages.items).toHaveLength(1)
  expect(groupMessageRows(messages.items)).toMatchObject([{ count: 1 }])
})

it('keeps different recovery labels in separate rows for the same failure kind', () => {
  const messages = useMessagesStore()
  const common = { failure: { kind: 'worktree-inspection', repository: '/repo' },
    severity: 'error' as const, source: WORKTREE_COPY.heading, text: 'Inspection failed' }
  messages.add({ ...common, key: 'refresh', identity: { kind: 'worktree-inspection', subject: 'refresh' },
    action: { label: WORKTREE_COPY.refresh, run: async () => {} } })
  messages.add({ ...common, key: 'reopen', identity: { kind: 'worktree-inspection', subject: 'reopen' },
    action: { label: 'Reopen', run: async () => {} } })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  expect(messages.unread.error).toBe(2)
})

it('keeps another worktree failure after one worktree recovers', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const input = { failure: { kind: 'worktree-status', code: 'git', repository: '/repo' },
    severity: 'error' as const, source: WORKTREE_COPY.heading, text: 'Worktree inspection failed' }
  const first = JSON.stringify(['worktree-status', '/repo', '/first'])
  const second = JSON.stringify(['worktree-status', '/repo', '/second'])
  messages.add({ ...input, key: first })
  messages.add({ ...input, key: second })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toMatchObject([{ count: 2 }])
  messages.dismissKey(first)
  expect(messages.items).toMatchObject([{ key: second, count: 1 }])
  expect(toasts.items).toHaveLength(1)
  messages.dismissKey(second)
  expect(messages.items).toHaveLength(0)
  expect(toasts.items).toHaveLength(0)
})

it('coalesces seven retries within the window and separates paths and later failures', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const addFailure = (path: string) => {
    const subject = WORKTREE_INSPECTION_MESSAGE_IDENTITY.subject('/repo', path, 'worktree')
    return messages.add({
      key: WORKTREE_INSPECTION_MESSAGE_IDENTITY.key(subject),
      identity: { kind: WORKTREE_INSPECTION_MESSAGE_IDENTITY.kind, subject },
      failure: { kind: WORKTREE_INSPECTION_MESSAGE_IDENTITY.kind,
        code: 'worktree', repository: '/repo' },
      severity: 'error', source: WORKTREE_COPY.heading,
      text: 'The repository changed on disk; reopen it.',
    })
  }
  const first = addFailure('/first')
  for (let index = 1; index < 7; index += 1) expect(addFailure('/first')).toBe(first)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ id: first, count: 7 })
  expect(messages.unread.error).toBe(1)
  const second = addFailure('/second')
  expect(second).not.toBe(first)
  expect(messages.unread.error).toBe(2)
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS)
  const later = addFailure('/first')
  expect(later).not.toBe(first)
  expect(messages.items).toMatchObject([
    { id: first, count: 7 },
    { id: second, count: 1 },
    { id: later, count: 1 },
  ])
  expect(messages.unread.error).toBe(3)
  expect(groupMessageRows(messages.items)).toHaveLength(3)
  messages.markRead()
  expect(messages.unread.error).toBe(0)
})

it('resolves worktree inspection failures by path in either recovery order', () => {
  const messages = useMessagesStore()
  const input = { failure: { kind: 'worktree-inspection', code: 'worktree', repository: '/repo' },
    severity: 'error' as const, source: WORKTREE_COPY.heading, text: 'Inspection failed' }
  const first = { kind: 'worktree-inspection' as const, subject: JSON.stringify(['/repo', '/first', 'worktree']) }
  const second = { kind: 'worktree-inspection' as const, subject: JSON.stringify(['/repo', '/second', 'worktree']) }
  messages.add({ ...input, key: 'first', identity: first })
  messages.add({ ...input, key: 'second', identity: second })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  messages.dismissIdentity(second, input.failure)
  expect(messages.items).toMatchObject([{ identity: first }])
  messages.add({ ...input, key: 'second', identity: second })
  messages.dismissIdentity(first, input.failure)
  expect(messages.items).toMatchObject([{ identity: second }])
})

it('dismisses only the matching failure scope after its operation succeeds', () => {
  const messages = useMessagesStore()
  const identity = { kind: 'repository-open' as const, subject: 'load' }
  for (const repository of ['/first', '/second']) messages.add({ key: 'repository-load', identity,
    failure: { kind: 'repository-load', code: 'git', repository },
    severity: 'error', source: 'Repository', text: 'History failed' })
  expect(messages.items).toHaveLength(2)
  expect(useToastStore().items).toHaveLength(2)

  messages.dismissIdentity(identity, { kind: 'repository-load', code: 'provider', repository: '/first' })

  expect(messages.items).toMatchObject([{ failure: { repository: '/second' } }])
  expect(useToastStore().items).toHaveLength(1)
  expect(useToastStore().items[0]?.key).toBe(messages.items[0]?.key)
})

it.each([REPOSITORY_PROVIDER_LEASE_BUSY_CODE])(
  'queues a forwarded busy refusal until the retry budget is exhausted: %s', code => {
    const messages = useMessagesStore()
    messages.add({ key: code, failure: { kind: 'repository-load', code }, severity: 'error',
      source: 'Repository', text: 'worker busy' })
    expect(messages.items).toHaveLength(0)
    messages.add({ key: code, failure: { kind: 'repository-load', code }, severity: 'error',
      source: 'Repository', text: 'worker busy' }, { exhaustedTransient: true })
    expect(messages.items).toMatchObject([{ failure: { code } }])
    expect(useToastStore().items).toHaveLength(1)
  },
)

it('keeps an Operation failure separate when its source or text changes', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const input = { key: 'repo:failure', severity: 'error' as const,
    source: MESSAGE_COPY.operationSource, text: 'Failure' }
  const id = messages.add(input)
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS - 1)
  messages.add({ ...input, source: 'Worktree' })
  messages.add({ ...input, text: 'Branches failed' })
  expect(messages.items).toHaveLength(3)
  expect(messages.items.map(item => item.count)).toEqual([1, 1, 1])
  expect(messages.items.map(item => [item.source, item.text])).toEqual([
    [MESSAGE_COPY.operationSource, 'Failure'], ['Worktree', 'Failure'],
    [MESSAGE_COPY.operationSource, 'Branches failed'],
  ])
  messages.add(input)
  expect(messages.items).toHaveLength(3)
  expect(messages.items.at(-1)).toMatchObject({ id, count: 2 })
  expect(toasts.items).toHaveLength(3)
  messages.markRead()
  expect(messages.unread.error).toBe(0)
  messages.add(input)
  expect(messages.items.at(-1)).toMatchObject({ id, count: 3 })
  expect(messages.unread.error).toBe(1)
})

it('raises a new toast for a repeat at the dedupe window boundary and bounds retained messages', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const input = { key: 'repo:failure', severity: 'info' as const, source: 'Repository', text: 'Failure' }
  messages.add(input)
  const firstToastId = useToastStore().items[0]?.id
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS)
  messages.add(input)
  expect(messages.items).toHaveLength(2)
  expect(messages.items.map(item => item.count)).toEqual([1, 1])
  expect(useToastStore().sequence).toBe(2)
  expect(useToastStore().items[0]?.id).not.toBe(firstToastId)
  for (let index = 0; index < MESSAGE_LIMIT; index += 1) {
    messages.add({ ...input, key: `info:${index}` })
  }
  expect(messages.items).toHaveLength(MESSAGE_LIMIT)
  expect(messages.items[0]?.key).toBe('info:0')
  messages.dismiss(messages.items[0]!.id)
  expect(messages.items).toHaveLength(MESSAGE_LIMIT - 1)
  messages.clear()
  expect(messages.items).toHaveLength(0)
})

it('retains every unresolved failure beyond the informational display limit', () => {
  const messages = useMessagesStore()
  const failures = MESSAGE_LIMIT + 1
  for (let index = 0; index < failures; index += 1) {
    messages.add({ key: `failure:${index}`, severity: 'error', source: 'Repository',
      text: `Failure ${index}`, action: { label: 'Retry', run: async () => {} } })
  }
  expect(messages.items).toHaveLength(failures)
  expect(new Set(messages.items.map(item => item.key)).size).toBe(failures)
  expect(messages.items.filter(item => item.action?.label === 'Retry')).toHaveLength(failures)
})

it('shows informational messages in a toast and the footer history', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const before = Date.now()
  messages.add({ key: 'status', severity: 'info', source: 'Workspace', text: 'Scan complete' })
  expect(messages.items[0]?.timestamp).toBeGreaterThanOrEqual(before)
  expect(messages.unread.info).toBe(1)
  expect(toasts.items).toMatchObject([{ kind: 'success', message: 'Scan complete' }])
})

it('dismisses only messages from the requested workspace key', () => {
  const messages = useMessagesStore()
  messages.add({ key: 'workspace-view:notice', severity: 'warning', source: 'Workspace', text: 'Saved file is missing' })
  messages.add({ key: 'review:failure', severity: 'error', source: 'Review', text: 'Review unavailable' })
  expect(messages.items.length).toBeGreaterThan(0)
  messages.dismissKey('workspace-view:notice')
  expect(messages.items.map(item => item.key)).toEqual(['review:failure'])
})

it.each(['id', 'key', 'clear'] as const)('retires an actionable toast when its message is dismissed by %s', mode => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const run = vi.fn(async () => {})
  const id = messages.add({ key: 'remote-disconnect:repo', severity: 'error', source: 'Remote', text: 'Disconnected',
    action: { label: 'Connect again', run } })
  expect(messages.items).toHaveLength(1)
  expect(toasts.items).toHaveLength(1)

  if (mode === 'id') messages.dismiss(id)
  else if (mode === 'key') messages.dismissKey('remote-disconnect:repo')
  else messages.clear()

  expect(messages.items).toHaveLength(0)
  expect(toasts.items).toHaveLength(0)
  expect(run).not.toHaveBeenCalled()
})

it('retires only the current action while retaining its failure and toast', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const first = { label: 'Retry', identity: 'history:repo', run: vi.fn(async () => {}) }
  const second = { label: 'Retry', identity: 'history:repo', run: vi.fn(async () => {}) }
  const input = { key: 'history:repo', severity: 'error' as const, source: 'History', text: 'Read failed' }
  const id = messages.add({ ...input, action: first })
  expect(messages.items).toHaveLength(1)
  messages.add({ ...input, action: second })
  messages.retireAction(id, first)
  expect(messages.items[0]?.action?.run).toBe(second.run)
  expect(toasts.items[0]?.action?.run).toBe(second.run)
  messages.retireAction(id, second)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ id, text: 'Read failed' })
  expect(messages.items[0]?.action).toBeUndefined()
  expect(toasts.items).toHaveLength(1)
  expect(toasts.items[0]?.action).toBeUndefined()
  expect(first.run).not.toHaveBeenCalled()
  expect(second.run).not.toHaveBeenCalled()
})

it('keeps distinct failure kinds separate despite identical text', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const toasts = useToastStore()
  messages.add({ key: 'repository:scheduler', failure: { kind: 'repository-load', repository: '/repo' }, severity: 'error', source: 'Repository', text: 'scheduler saturated' })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS - 1)
  messages.add({ key: 'graph:scheduler', failure: { kind: 'diff', repository: '/repo' }, severity: 'error', source: 'Graph', text: 'scheduler saturated' })
  expect(messages.items).toHaveLength(2)
  expect(messages.items.map(item => item.key)).toEqual(['repository:scheduler', 'graph:scheduler'])
  expect(toasts.items).toHaveLength(2)
})

it('keeps different failure subjects separate across buckets and call sites', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  for (const key of ['authored', 'reviewRequested', 'sync']) messages.add({
    key, failure: { kind: 'pr-inbox-account', provider: 'github|account-1' },
    severity: 'error', source: key, text: key === 'sync' ? ' Some pull requests could not be refreshed:  provider rate limit reached. ' : 'Some pull requests could not be refreshed: provider rate limit reached.',
  })
  expect(messages.items).toHaveLength(3)
  expect(messages.items.map(item => item.count)).toEqual([1, 1, 1])
  expect(toasts.items).toHaveLength(3)
  messages.add({ key: 'issues-background', failure: { kind: 'issues', repository: '/repo' }, severity: 'error', source: 'Loading issues', text: 'Could not load repository issues.' })
  toasts.show({ key: 'issues-operation', kind: 'error', failure: { kind: 'issues', repository: '/repo' }, message: 'Could not load repository issues.' })
  expect(messages.items).toHaveLength(5)
  expect(messages.items.slice(3).map(item => item.count)).toEqual([1, 1])
  expect(toasts.items).toHaveLength(5)
})

it('updates the failure code when one account refresh fails again', () => {
  const messages = useMessagesStore()
  const identity = { kind: 'pr-inbox-account' as const, subject: 'github|account-1' }
  messages.add({ key: 'first', identity, failure: { kind: 'pr-inbox-account', code: 'provider', provider: identity.subject },
    severity: 'error', source: 'Pull requests', text: 'Account refresh failed' })
  messages.add({ key: 'second', identity, failure: { kind: 'pr-inbox-account', code: 'transport', provider: identity.subject },
    severity: 'error', source: 'Pull requests', text: 'Account refresh failed' })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ count: 2, failure: { code: 'transport' } })
  expect(useToastStore().items).toHaveLength(1)
})

it('keeps different keys separate when the same text has a different severity', () => {
  const messages = useMessagesStore()
  messages.add({ key: 'scan:warning', severity: 'warning', source: 'Scan', text: 'Unavailable' })
  messages.add({ key: 'sync:error', severity: 'error', source: 'Sync', text: 'Unavailable' })
  expect(messages.items).toHaveLength(2)
  expect(messages.unread.warning).toBe(1)
  expect(messages.unread.error).toBe(1)
})

it('keeps different severities and text for one key separate', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const id = messages.add({ key: 'sync:failure', severity: 'warning', source: 'Sync', text: 'Unavailable' })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS - 1)
  messages.add({ key: 'sync:failure', severity: 'error', source: 'Sync', text: 'Still unavailable' })
  expect(messages.items).toMatchObject([
    { id, count: 1, severity: 'warning', text: 'Unavailable' },
    { count: 1, severity: 'error', text: 'Still unavailable' },
  ])
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  expect(messages.unread).toEqual({ error: 1, warning: 1, info: 0 })
})

it('keeps changed text for a repeated typed failure identity separate', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  messages.add({ key: 'linked', identity: { kind: 'component-progress', subject: '/linked' },
    failure: { kind: 'component-progress', repository: '/linked' },
    severity: 'error', source: 'Worktree', text: 'First failure' })
  const messageId = messages.items[0]?.id
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS - 1)
  messages.add({ key: 'linked', identity: { kind: 'component-progress', subject: '/linked' },
    failure: { kind: 'component-progress', repository: '/linked' },
    severity: 'error', source: 'Worktree', text: 'Second failure' })
  expect(messages.items).toMatchObject([
    { id: messageId, count: 1, key: 'linked', text: 'First failure' },
    { count: 1, text: 'Second failure' },
  ])
  messages.add({ key: 'linked', identity: { kind: 'component-progress', subject: '/linked' },
    failure: { kind: 'component-progress', repository: '/linked' },
    severity: 'error', source: 'Worktree', text: 'First failure' })
  expect(messages.items).toHaveLength(2)
  expect(messages.items.at(-1)).toMatchObject({ id: messageId, count: 2, text: 'First failure' })
  expect(groupMessageRows(messages.items)).toHaveLength(2)
})

it('keeps a scoped failure separate when it returns outside the renewal window', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const input = { key: 'review:plan', identity: { kind: 'review-analysis' as const, subject: 'review:plan' },
    failure: { kind: 'review-analysis', repository: '/repo' },
    severity: 'error' as const, source: 'Review plan', text: 'Review plan could not be loaded' }
  const first = messages.add(input)
  const toastId = toasts.items[0]?.id
  vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS * 2)
  toasts.dismiss(toastId!)
  const second = messages.add(input)
  expect(second).not.toBe(first)
  expect(messages.items).toHaveLength(2)
  expect(messages.items.map(item => item.count)).toEqual([1, 1])
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  expect(toasts.items).toMatchObject([{ message: input.text }])
})

it.each([{ name: 'update', options: { update: true } },
  { name: 'renewExact', options: { renewExact: true } }])(
  'keeps changed wording and expired repeats distinct for $name', async ({ options }) => {
    vi.useFakeTimers()
    const messages = useMessagesStore()
    const original = vi.fn(async () => {})
    const latest = vi.fn(async () => {})
    const separate = vi.fn(async () => {})
    const input = { key: 'history:repo', identity: { kind: 'indexing' as const, subject: '/repo' },
      failure: { kind: 'indexing', repository: '/repo' }, severity: 'error' as const,
      source: 'History' }
    const id = messages.add({ ...input, text: 'Read failed',
      action: { label: 'Retry', identity: input.key, run: original } }, options)
    const changedId = messages.add({ ...input, text: 'Read refused',
      action: { label: 'Retry', identity: input.key, run: latest } }, options)
    vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS * 2)
    messages.add({ ...input, text: 'Read refused',
      action: { label: 'Retry', identity: input.key, run: latest } }, options)
    const separateId = messages.add({ ...input, text: 'Read refused',
      action: { label: 'Retry', identity: 'other:repo', run: separate } }, options)
    expect(messages.items).toMatchObject([
      { id, count: 1, text: 'Read failed', action: { identity: input.key } },
      { id: changedId, count: 1, text: 'Read refused', action: { identity: input.key } },
      { count: 1, text: 'Read refused', action: { identity: input.key } },
      { count: 1, text: 'Read refused', action: { identity: 'other:repo' } },
    ])
    await messages.act(id)
    await messages.act(changedId)
    await messages.act(separateId)
    expect(original).toHaveBeenCalledOnce()
    expect(latest).toHaveBeenCalledOnce()
    expect(separate).toHaveBeenCalledOnce()
  })

it('journals a store error toast once with a typed source identity', () => {
  const toasts = useToastStore()
  const messages = useMessagesStore()
  toasts.show({ key: 'repository:load', kind: 'error', message: 'Could not load repository', details: 'index locked' })
  expect(toasts.items).toHaveLength(1)
  expect(messages.items).toMatchObject([{ identity: { kind: 'toast', subject: 'repository:load' }, detail: 'index locked' }])
})

it('keeps distinct operations separate when codes and messages match', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  for (const key of ['status', 'graph', 'branches']) messages.add({ key,
    failure: { kind: key, code: 'git' }, severity: 'error',
    source: key, text: 'Repository access is unavailable in this session.' })
  expect(messages.items).toHaveLength(3)
  expect(messages.items.map(item => item.count)).toEqual([1, 1, 1])
  expect(toasts.items).toHaveLength(3)
})

it('keeps changed failure text distinct from its earlier recovery', () => {
  const messages = useMessagesStore()
  const run = vi.fn(async () => {})
  messages.add({
    key: 'inbox:account', failure: { kind: 'provider', code: 'store', provider: 'account' },
    severity: 'error', source: 'Provider', text: 'Storage unavailable.', action: { label: 'Retry', run },
  })
  messages.add({
    key: 'inbox:account', failure: { kind: 'provider', code: 'network', provider: 'account' },
    severity: 'error', source: 'Provider', text: 'Network unavailable.',
  })
  expect(messages.items).toHaveLength(2)
  expect(messages.items).toMatchObject([
    { count: 1, failure: { code: 'store' }, text: 'Storage unavailable.' },
    { count: 1, failure: { code: 'network' }, text: 'Network unavailable.' },
  ])
  expect(messages.items[1]?.action).toBeUndefined()
  expect(run).not.toHaveBeenCalled()
})

it('deduplicates typed failures by source, code and connection instead of wording', () => {
  const messages = useMessagesStore()
  const input = { severity: 'error' as const, source: 'Repository issues',
    failure: { kind: 'issues', code: 'tracker', provider: 'connection-1', repository: '/repo' } }
  const first = messages.add({ ...input, key: 'issues:background', text: 'Tracker read failed.' })
  const repeated = messages.add({ ...input, key: 'issues:operation', text: 'Tracker request failed.',
    failure: { ...input.failure, kind: 'component-progress' } })
  messages.add({ ...input, key: 'issues:other-connection', text: 'Tracker request failed.',
    failure: { ...input.failure, provider: 'connection-2' } })
  messages.add({ ...input, key: 'issues:authorization', text: 'Tracker request failed.',
    failure: { ...input.failure, code: 'authorization' } })
  expect(repeated).toBe(first)
  expect(messages.items).toHaveLength(3)
  expect(messages.items[0]).toMatchObject({ count: 2, text: 'Tracker request failed.' })
  expect(messages.items.slice(1).map(item => item.failure?.code)).toEqual(['tracker', 'authorization'])
  messages.dismissKey('issues:operation')
  expect(messages.items).toHaveLength(3)
  messages.dismissKey('issues:background')
  expect(messages.items).toHaveLength(2)
})

it.each(['key', 'identity'] as const)('keeps a merged coded failure until its last owner recovers by %s', recovery => {
  const messages = useMessagesStore()
  const failure = { code: 'tracker', provider: 'connection-1', repository: '/repo' }
  const background = { key: 'issues:background', identity: { kind: 'issues' as const, subject: 'background' },
    failure: { ...failure, kind: 'issues' } }
  const operation = { key: 'issues:operation', identity: { kind: 'component-progress' as const, subject: 'operation' },
    failure: { ...failure, kind: 'component-progress' } }
  const shared = { severity: 'error' as const, source: 'Repository issues', text: 'Tracker request failed.' }
  const first = messages.add({ ...shared, ...background })
  expect(messages.add({ ...shared, ...operation })).toBe(first)
  expect(messages.items).toHaveLength(1)

  if (recovery === 'key') messages.dismissKey(operation.key)
  else messages.dismissIdentity(operation.identity, operation.failure)
  expect(messages.items).toMatchObject([{ id: first, identity: background.identity, failure: { kind: 'issues', code: 'tracker' } }])

  if (recovery === 'key') messages.dismissKey(background.key)
  else messages.dismissIdentity(background.identity, background.failure)
  expect(messages.items).toHaveLength(0)
})

it.each(['repository_identity_changed', 'repository_metadata_changed', 'repository_scope_busy',
  'scheduler_saturated'] as const)(
  'keeps an unexhausted %s response out of Messages', code => {
    const messages = useMessagesStore()
    messages.add({ key: code, severity: 'error', source: 'Repository', text: 'Temporarily unavailable',
      failure: { kind: 'repository-load', code, repository: '/repo' } })
    expect(messages.items).toHaveLength(0)
    messages.add({ key: code, severity: 'error', source: 'Repository', text: 'Retry limit reached',
      failure: { kind: 'repository-load', code, repository: '/repo' } }, { exhaustedTransient: true })
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.failure?.code).toBe(code)
  })

it('keeps credential approval out of Messages even after an operation is exhausted', () => {
  const messages = useMessagesStore()
  messages.add({ key: 'credential-approval', severity: 'error', source: 'Provider', text: 'Waiting',
    failure: { kind: 'provider-account', code: CREDENTIAL_STORE_PENDING_CODE } }, { exhaustedTransient: true })
  expect(messages.items).toHaveLength(0)
  expect(useToastStore().items).toHaveLength(0)
})

it('keeps an actionless failure separate from an actionable failure', () => {
  const messages = useMessagesStore()
  const action = { label: 'Retry', run: vi.fn(async () => {}) }
  messages.add({
    key: 'inbox:account', failure: { kind: 'provider', code: 'network', provider: 'account' },
    severity: 'error', source: 'Provider', text: 'Network unavailable.', action,
  })
  messages.add({
    key: 'inbox:account', failure: { kind: 'provider', code: 'network', provider: 'account' },
    severity: 'error', source: 'Provider', text: 'Network unavailable.',
  })
  expect(messages.items).toHaveLength(2)
  expect(messages.items).toMatchObject([
    { count: 1, failure: { code: 'network' }, action: { label: 'Retry' } },
    { count: 1, failure: { code: 'network' } },
  ])
  expect(messages.items[0]?.action?.run).toBe(action.run)
  expect(messages.items[1]?.action).toBeUndefined()
  expect(groupMessageRows(messages.items)).toHaveLength(2)
})

it.each([true, false])('keeps differing action availability separate with older disabled: %s', olderDisabled => {
  const messages = useMessagesStore()
  const run = vi.fn(async () => {})
  const common = { key: 'inbox:account', failure: { kind: 'provider', code: 'network', provider: 'account' },
    severity: 'error' as const, source: 'Provider', text: 'Network unavailable.' }
  messages.add({ ...common, action: { label: 'Retry', identity: 'account:retry', run,
    disabled: () => olderDisabled } })
  messages.add({ ...common, action: { label: 'Retry', identity: 'account:retry', run,
    disabled: () => !olderDisabled } })
  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  expect(messages.items.map(item => item.action?.disabled?.())).toEqual([olderDisabled, !olderDisabled])
})

it('retires every divergent failure owned by one key', () => {
  const messages = useMessagesStore()
  const common = { key: 'inbox:account', severity: 'error' as const, source: 'Provider' }
  messages.add({ ...common, text: 'Storage unavailable.' })
  messages.add({ ...common, text: 'Network unavailable.' })
  expect(messages.items).toHaveLength(2)
  messages.dismissKey(common.key)
  expect(messages.items).toHaveLength(0)
  expect(useToastStore().items).toHaveLength(0)
})

it('keeps different recovery labels actionable for the same target', async () => {
  const messages = useMessagesStore()
  const first = vi.fn(async () => {})
  const latest = vi.fn(async () => {})
  const input = { key: 'review:page', identity: { kind: 'review-analysis' as const, subject: 'review:page' },
    failure: { kind: 'review-analysis', repository: '/repo' }, severity: 'error' as const,
    source: 'Review plan', text: 'Page unavailable' }
  const id = messages.add({ ...input, action: { label: 'Retry', identity: input.key, run: first } })
  const latestId = messages.add({ ...input, action: { label: 'Link repository', identity: input.key, run: latest } })

  expect(messages.items).toMatchObject([
    { id, count: 1, action: { label: 'Retry' } },
    { id: latestId, count: 1, action: { label: 'Link repository' } },
  ])
  expect(groupMessageRows(messages.items)).toHaveLength(2)
  await messages.act(id)
  await messages.act(latestId)
  expect(latest).toHaveBeenCalledOnce()
  expect(first).toHaveBeenCalledOnce()
})

it('renews a shared recovery while keeping distinct untagged retries actionable', async () => {
  const messages = useMessagesStore()
  const first = vi.fn(async () => {})
  const latest = vi.fn(async () => {})
  const separateFirst = vi.fn(async () => {})
  const separateSecond = vi.fn(async () => {})
  const input = { key: 'index:/repo', identity: { kind: 'indexing' as const, subject: '/repo' },
    failure: { kind: 'indexing', repository: '/repo' }, severity: 'error' as const,
    source: 'History', text: 'Could not read the index' }
  const id = messages.add({ ...input, action: { label: 'Retry', identity: 'index:/repo', run: first } })
  messages.add({ ...input, action: { label: 'Retry', identity: 'index:/repo', run: latest } })

  expect(messages.items).toMatchObject([{ id, count: 2 }])
  const firstSeparateId = messages.add({ ...input, action: { label: 'Retry', run: separateFirst } })
  const secondSeparateId = messages.add({ ...input, action: { label: 'Retry', run: separateSecond } })
  expect(messages.items).toHaveLength(3)
  expect(new Set(messages.items.map(item => item.key)).size).toBe(3)
  expect(groupMessageRows(messages.items)).toHaveLength(3)
  await messages.act(id)
  await messages.act(firstSeparateId)
  await messages.act(secondSeparateId)
  expect(latest).toHaveBeenCalledOnce()
  expect(first).not.toHaveBeenCalled()
  expect(separateFirst).toHaveBeenCalledOnce()
  expect(separateSecond).toHaveBeenCalledOnce()
})

it('groups a shared action identity while keeping its latest recovery', async () => {
  const messages = useMessagesStore()
  const first = vi.fn(async () => {})
  const latest = vi.fn(async () => {})
  const common = { failure: { kind: 'worktree-inspection', repository: '/repo' },
    severity: 'error' as const, source: WORKTREE_COPY.heading, text: 'Inspection failed' }
  messages.add({ ...common, key: 'sidebar', identity: { kind: 'worktree-inspection', subject: 'sidebar' },
    action: { label: WORKTREE_COPY.refresh, identity: 'refresh:/repo', run: first } })
  const id = messages.add({ ...common, key: 'manager', identity: { kind: 'worktree-inspection', subject: 'manager' },
    action: { label: WORKTREE_COPY.refresh, identity: 'refresh:/repo', run: latest } })

  expect(messages.items).toHaveLength(2)
  expect(groupMessageRows(messages.items)).toMatchObject([{ count: 2 }])
  await messages.act(id)
  expect(latest).toHaveBeenCalledOnce()
  expect(first).not.toHaveBeenCalled()
})
