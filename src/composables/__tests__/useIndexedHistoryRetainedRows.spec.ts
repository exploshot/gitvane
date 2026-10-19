import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { effectScope, ref } from 'vue'

import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useIndexedHistory } from '@/composables/useIndexedHistory'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { CommitNode, GraphSeedFilter } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const SETTLE_MS = 80
const OLD_SHA = 'a'.repeat(40)
const NEW_SHA = 'b'.repeat(40)

beforeEach(() => {
  vi.useFakeTimers()
  vi.resetAllMocks()
  setActivePinia(createPinia())
})
afterEach(() => { vi.useRealTimers() })

function node(sha: string, summary: string): CommitNode {
  return { ...childCommit, sha, parents: [], summary }
}

function range(snapshot: string, start: number, nodes: CommitNode[]) {
  return { status: 'ok', data: {
    snapshot, start, indexedCount: nodes.length, isComplete: true, layoutPending: false, nodes,
    layout: nodes.map((commit, row) => ({ sha: commit.sha, row, lane: 0, edges: [] })),
  } }
}

it('keeps the previous rows displayable until a restarted index delivers fresh ones', async () => {
  let deliverFresh!: () => void
  commands.getCommitIndexStatus
    .mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'first', indexedCount: 1, totalCount: 1, isComplete: true } })
    .mockResolvedValueOnce({ status: 'ok', data: { refs: [], snapshot: 'second', indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockImplementation((_path: string, { snapshot, start }: { snapshot: string; start: number }) => snapshot === 'first'
    ? Promise.resolve(range(snapshot, start, [node(OLD_SHA, 'old')]))
    : new Promise(resolve => { deliverFresh = () => resolve(range(snapshot, start, [node(NEW_SHA, 'new')])) }))
  const context = ref('before')
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(ref('/repo'), context, ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(SETTLE_MS)
  expect(history.nodes.value.get(0)?.summary).toBe('old')
  expect(history.retiredNodes.value.size).toBe(0)

  context.value = 'after'
  await vi.advanceTimersByTimeAsync(SETTLE_MS)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(2)
  expect(history.snapshot.value).toBe('second')
  expect(history.nodes.value.size).toBe(0)
  expect(history.retiredNodes.value.get(0)?.summary).toBe('old')
  expect(history.retiredLayout.value.get(0)?.sha).toBe(OLD_SHA)

  deliverFresh()
  await vi.advanceTimersByTimeAsync(SETTLE_MS)
  expect(history.nodes.value.get(0)?.summary).toBe('new')
  expect(history.retiredNodes.value.size).toBe(0)
  expect(history.retiredLayout.value.size).toBe(0)
  scope.stop()
})

it('drops retained rows when the repository itself changes', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'first', indexedCount: 1, totalCount: 1, isComplete: true } })
  commands.getCommitRange.mockImplementation((_path: string, { snapshot, start }: { snapshot: string; start: number }) => Promise.resolve(range(snapshot, start, [node(OLD_SHA, 'old')])))
  const path = ref('/repo')
  const scope = effectScope()
  const history = scope.run(() => useIndexedHistory(path, ref('tab'), ref<GraphSeedFilter | null>(null)))!
  await vi.advanceTimersByTimeAsync(SETTLE_MS)
  expect(history.nodes.value.size).toBe(1)
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => undefined))
  path.value = '/other'
  await vi.advanceTimersByTimeAsync(SETTLE_MS)
  expect(history.nodes.value.size).toBe(0)
  expect(history.retiredNodes.value.size).toBe(0)
  scope.stop()
})

it('registers indexing as a background task that settles when the index completes and fails with a retry', async () => {
  commands.getCommitIndexStatus
    .mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'index unavailable' } })
  commands.getCommitRange.mockResolvedValue(range('first', 0, [node(OLD_SHA, 'old')]))
  const tasks = useBackgroundTasksStore()
  const scope = effectScope()
  scope.run(() => useIndexedHistory(ref('/repo'), ref('tab'), ref<GraphSeedFilter | null>(null)))
  expect(tasks.tasks.filter(task => task.kind === 'indexing')).toMatchObject([{ phase: 'queued', repoPath: '/repo' }])
  await vi.advanceTimersByTimeAsync(0)
  expect(tasks.tasks.filter(task => task.kind === 'indexing')).toHaveLength(0)
  expect(tasks.failures.map(failure => [failure.kind, failure.repoPath, failure.message])).toEqual([['indexing', '/repo', 'index unavailable']])
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'first', indexedCount: 1, totalCount: 1, isComplete: true } })
  tasks.retry(tasks.failures[0]!.id)
  expect(tasks.failures.map(failure => failure.message)).toEqual(['index unavailable'])
  await vi.advanceTimersByTimeAsync(SETTLE_MS)
  expect(tasks.tasks).toHaveLength(0)
  expect(tasks.failures).toHaveLength(0)
  scope.stop()
})
