import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, markRaw, nextTick, ref } from 'vue'

import { makeSignature } from '@/components/molecules/__tests__/repositoryFixtures'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import { INDEX_RECOVERY_MS } from '@/composables/useIndexedHistory'
import { useWorktreeRowGroups } from '@/composables/useWorktreeRowGroups'
import { INDEX_COPY, INDEX_RETRY_MULTIPLIER, WIP_POSITION_MAX_ATTEMPTS } from '@/constants/indexedHistory'
import type { CommitNode } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitPosition: vi.fn(), getCommitRange: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { vi.useRealTimers() })

function worktree(path: string, headOid: string): GraphWorktree {
  return { path, headOid, branchName: null, changeCount: 1, isCurrent: false }
}
function commit(sha: string): CommitNode {
  return { sha, parents: [], author: makeSignature('x', 0), committer: makeSignature('x', 0), summary: '', body: null }
}

function fixture(options: {
  path?: string | null
  snapshot?: string | null
  indexedCount?: number
  isComplete?: boolean
  worktrees?: GraphWorktree[]
  seedCommits?: CommitNode[]
} = {}) {
  const scope = effectScope()
  const path = ref<string | null>(options.path ?? '/repo')
  const snapshot = ref<string | null>(options.snapshot ?? 'snap-1')
  const indexedCount = ref(options.indexedCount ?? 0)
  const isComplete = ref(options.isComplete ?? false)
  const worktrees = ref<GraphWorktree[]>(options.worktrees ?? [])
  const seedCommits = ref<CommitNode[]>(options.seedCommits ?? [])
  const report = vi.fn()
  const groups = scope.run(() => useWorktreeRowGroups(path, snapshot, indexedCount, isComplete, worktrees, seedCommits, report))!
  return { scope, path, snapshot, indexedCount, isComplete, worktrees, seedCommits, report, groups }
}

async function settle(): Promise<void> { for (let i = 0; i < 8; i += 1) await nextTick() }

describe('worktree row groups', () => {
  it('keeps only dirty siblings at a shared HEAD', () => {
    const dirty = worktree('/dirty', 'head-a')
    const clean = { ...worktree('/clean', 'head-a'), changeCount: 0 }
    const state = fixture({ worktrees: [clean, dirty], seedCommits: [commit('head-a')] })
    expect(state.groups.value).toEqual([{ commitPosition: 0, worktrees: [dirty] }])
    state.scope.stop()
  })

  it('requests only dirty HEAD positions and drops a group when it becomes clean', async () => {
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 7 })
    const dirty = worktree('/dirty', 'head-a')
    const clean = { ...worktree('/clean', 'head-b'), changeCount: 0 }
    const state = fixture({ indexedCount: 10, worktrees: [clean, dirty] })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'snap-1', dirty.headOid)
    expect(state.groups.value).toEqual([{ commitPosition: 7, worktrees: [dirty] }])
    state.worktrees.value = [clean, { ...dirty, changeCount: 0 }]
    await settle()
    expect(state.groups.value).toEqual([])
    state.scope.stop()
  })

  it('reuses the dirty HEAD set when only index progress changes', async () => {
    let changeCountReads = 0
    const dirty = markRaw({ ...worktree('/dirty', 'head'), get changeCount() { changeCountReads += 1; return 1 } })
    const state = fixture({ worktrees: [dirty], seedCommits: [commit('head')] })
    await settle()
    expect(state.groups.value).toHaveLength(1)
    expect(changeCountReads).toBeGreaterThan(0)
    const readsBeforeProgress = changeCountReads
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 0 })
    state.indexedCount.value = 1
    await settle()
    expect(state.groups.value).toHaveLength(1)
    expect(changeCountReads).toBe(readsBeforeProgress + 1)
    state.scope.stop()
  })


  it('resolves cold-seed positions synchronously with zero RPC calls before indexing starts', async () => {
    const state = fixture({
      indexedCount: 0,
      worktrees: [worktree('/a', 'sha-b'), worktree('/b', 'sha-a')],
      seedCommits: [commit('sha-a'), commit('sha-b')],
    })
    await settle()
    expect(commands.getCommitPosition).not.toHaveBeenCalled()
    expect(state.groups.value).toEqual([
      { commitPosition: 0, worktrees: [worktree('/b', 'sha-a')] },
      { commitPosition: 1, worktrees: [worktree('/a', 'sha-b')] },
    ])
    state.scope.stop()
  })

  it('transitions from cold-seed to durable RPC positions without a full rescan once indexing begins', async () => {
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 42 })
    const state = fixture({
      indexedCount: 0,
      worktrees: [worktree('/a', 'head-a')],
      seedCommits: [commit('head-a')],
    })
    await settle()
    expect(state.groups.value).toEqual([{ commitPosition: 0, worktrees: [worktree('/a', 'head-a')] }])
    state.indexedCount.value = 5_000_000
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'snap-1', 'head-a')
    expect(state.groups.value).toEqual([{ commitPosition: 42, worktrees: [worktree('/a', 'head-a')] }])
    state.scope.stop()
  })

  it('resolves three distinct HEADs to independently grouped positions', async () => {
    commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) =>
      ({ status: 'ok', data: { 'head-a': 5, 'head-b': 1, 'head-c': 9 }[sha] as number }))
    const state = fixture({
      indexedCount: 100,
      worktrees: [worktree('/a', 'head-a'), worktree('/b', 'head-b'), worktree('/c', 'head-c')],
    })
    await settle()
    expect(state.groups.value).toEqual([
      { commitPosition: 1, worktrees: [worktree('/b', 'head-b')] },
      { commitPosition: 5, worktrees: [worktree('/a', 'head-a')] },
      { commitPosition: 9, worktrees: [worktree('/c', 'head-c')] },
    ])
    state.scope.stop()
  })

  it('bounds lookups to two concurrent HEADs and starts a third once one resolves', async () => {
    const deferred: Array<(value: { status: 'ok'; data: number }) => void> = []
    commands.getCommitPosition.mockImplementation(() => new Promise(resolve => { deferred.push(resolve) }))
    const state = fixture({
      indexedCount: 10,
      worktrees: [worktree('/a', 'head-a'), worktree('/b', 'head-b'), worktree('/c', 'head-c')],
    })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    deferred[0]!({ status: 'ok', data: 1 })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(3)
    state.scope.stop()
  })

  it('retries a null position result only once indexedCount advances, not on unrelated worktree re-renders', async () => {
    commands.getCommitPosition.mockResolvedValueOnce({ status: 'ok', data: null })
    const state = fixture({ indexedCount: 100, worktrees: [worktree('/a', 'head-a')] })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.groups.value).toEqual([])
    state.worktrees.value = [worktree('/a', 'head-a')]
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    commands.getCommitPosition.mockResolvedValueOnce({ status: 'ok', data: 7 })
    state.indexedCount.value = 200
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.groups.value).toEqual([{ commitPosition: 7, worktrees: [worktree('/a', 'head-a')] }])
    state.scope.stop()
  })

  it('marks an unresolved HEAD permanently absent only once indexing is complete', async () => {
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: null })
    const state = fixture({ indexedCount: 100, isComplete: false, worktrees: [worktree('/a', 'head-a')] })
    await settle()
    expect(state.groups.value).toEqual([])
    state.isComplete.value = true
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.groups.value).toEqual([])
    commands.getCommitPosition.mockClear()
    state.indexedCount.value = 300
    await settle()
    expect(commands.getCommitPosition).not.toHaveBeenCalled()
    state.scope.stop()
  })

  it('reports an RPC error and retries after the recovery delay without permanently dropping the HEAD', async () => {
    commands.getCommitPosition
      .mockResolvedValueOnce({ status: 'error', error: { message: 'Index temporarily unavailable' } })
      .mockResolvedValueOnce({ status: 'ok', data: 3 })
    const state = fixture({ indexedCount: 100, worktrees: [worktree('/a', 'head-a')] })
    await settle()
    expect(state.report).toHaveBeenLastCalledWith('Index temporarily unavailable')
    expect(state.groups.value).toEqual([])
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS - 1)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.groups.value).toEqual([{ commitPosition: 3, worktrees: [worktree('/a', 'head-a')] }])
    expect(state.report).toHaveBeenLastCalledWith(null)
    state.scope.stop()
  })

  it('backs off failed position lookups and stops after a terminal error', async () => {
    commands.getCommitPosition.mockRejectedValue(new Error('Transport unavailable'))
    const state = fixture({ indexedCount: 100, worktrees: [worktree('/a', 'head-a')] })
    await settle()

    for (let attempts = 1; attempts < WIP_POSITION_MAX_ATTEMPTS; attempts += 1) {
      expect(commands.getCommitPosition).toHaveBeenCalledTimes(attempts)
      const delay = INDEX_RECOVERY_MS * INDEX_RETRY_MULTIPLIER ** (attempts - 1)
      await vi.advanceTimersByTimeAsync(delay - 1)
      expect(commands.getCommitPosition).toHaveBeenCalledTimes(attempts)
      await vi.advanceTimersByTimeAsync(1)
      await settle()
    }

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(WIP_POSITION_MAX_ATTEMPTS)
    expect(state.report).toHaveBeenLastCalledWith(INDEX_COPY.positionLookupFailed)
    expect(vi.getTimerCount()).toBe(0)

    state.indexedCount.value += 1
    state.worktrees.value = [worktree('/a', 'head-a')]
    await settle()
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * INDEX_RETRY_MULTIPLIER ** WIP_POSITION_MAX_ATTEMPTS)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(WIP_POSITION_MAX_ATTEMPTS)
    expect(state.report).toHaveBeenLastCalledWith(INDEX_COPY.positionLookupFailed)

    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 7 })
    state.worktrees.value = [worktree('/a', 'head-a'), worktree('/b', 'head-b')]
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(WIP_POSITION_MAX_ATTEMPTS + 1)
    expect(state.report).toHaveBeenLastCalledWith(INDEX_COPY.positionLookupFailed)

    state.worktrees.value = [worktree('/b', 'head-b')]
    await settle()
    expect(state.report).toHaveBeenLastCalledWith(null)
    state.scope.stop()
  })

  it('discards a stale response after the repository changes', async () => {
    let resolveOld!: (value: { status: 'ok'; data: number }) => void
    const old = new Promise<{ status: 'ok'; data: number }>(resolve => { resolveOld = resolve })
    commands.getCommitPosition.mockReturnValueOnce(old).mockResolvedValueOnce({ status: 'ok', data: 9 })
    const state = fixture({ indexedCount: 100, worktrees: [worktree('/a', 'head-a')] })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    state.path.value = '/other-repo'
    state.snapshot.value = 'snap-2'
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    resolveOld({ status: 'ok', data: 500 })
    await settle()
    expect(state.groups.value).toEqual([{ commitPosition: 9, worktrees: [worktree('/a', 'head-a')] }])
    state.scope.stop()
  })

  it('resets the position cache when the snapshot changes so prior positions do not leak', async () => {
    commands.getCommitPosition.mockResolvedValueOnce({ status: 'ok', data: 9 }).mockResolvedValueOnce({ status: 'ok', data: 40 })
    const state = fixture({ indexedCount: 100, worktrees: [worktree('/a', 'head-a')] })
    await settle()
    expect(state.groups.value).toEqual([{ commitPosition: 9, worktrees: [worktree('/a', 'head-a')] }])
    state.snapshot.value = 'snap-2'
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(commands.getCommitPosition).toHaveBeenLastCalledWith('/repo', 'snap-2', 'head-a')
    expect(state.groups.value).toEqual([{ commitPosition: 40, worktrees: [worktree('/a', 'head-a')] }])
    state.scope.stop()
  })

  it('cancels recovery polling when its owning scope is disposed', async () => {
    commands.getCommitPosition.mockRejectedValue(new Error('Transport unavailable'))
    const state = fixture({ indexedCount: 100, worktrees: [worktree('/a', 'head-a')] })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.report).toHaveBeenLastCalledWith('Transport unavailable')
    state.scope.stop()
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
  })

  it('keeps physical permits until finally across rapid context changes bounded to concurrency 2', async () => {
    let activePhysical = 0
    let maxPhysicalActive = 0
    const deferred: Array<(value: { status: 'ok'; data: number }) => void> = []

    commands.getCommitPosition.mockImplementation(() => {
      activePhysical += 1
      maxPhysicalActive = Math.max(maxPhysicalActive, activePhysical)
      return new Promise<{ status: 'ok'; data: number }>(resolve => {
        deferred.push(val => {
          activePhysical -= 1
          resolve(val)
        })
      })
    })

    const state = fixture({
      indexedCount: 100,
      worktrees: [worktree('/a', 'head-a'), worktree('/b', 'head-b')],
    })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(activePhysical).toBe(2)
    expect(maxPhysicalActive).toBe(2)

    state.snapshot.value = 'snap-2'
    await settle()
    expect(maxPhysicalActive).toBeLessThanOrEqual(2)
    expect(activePhysical).toBe(2)

    deferred[0]!({ status: 'ok', data: 991 })
    await settle()
    expect(maxPhysicalActive).toBeLessThanOrEqual(2)

    deferred[1]!({ status: 'ok', data: 992 })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(4)
    expect(maxPhysicalActive).toBeLessThanOrEqual(2)

    deferred[2]!({ status: 'ok', data: 10 })
    deferred[3]!({ status: 'ok', data: 20 })
    await settle()

    expect(activePhysical).toBe(0)
    expect(state.groups.value).toEqual([
      { commitPosition: 10, worktrees: [worktree('/a', 'head-a')] },
      { commitPosition: 20, worktrees: [worktree('/b', 'head-b')] },
    ])
    state.scope.stop()
  })

  it('retries delayed null reply when completion flips before response arrives without busy-looping', async () => {
    let resolveDelayed!: (value: { status: 'ok'; data: number | null }) => void
    const delayed = new Promise<{ status: 'ok'; data: number | null }>(resolve => {
      resolveDelayed = resolve
    })
    commands.getCommitPosition
      .mockReturnValueOnce(delayed)
      .mockResolvedValueOnce({ status: 'ok', data: 42 })

    const state = fixture({
      indexedCount: 100,
      isComplete: false,
      worktrees: [worktree('/a', 'head-a')],
    })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)

    state.isComplete.value = true
    await settle()

    resolveDelayed({ status: 'ok', data: null })
    await settle()

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.groups.value).toEqual([{ commitPosition: 42, worktrees: [worktree('/a', 'head-a')] }])
    state.scope.stop()
  })

  it('requeues worktrees on path-only context change with identical snapshot, count, and list', async () => {
    commands.getCommitPosition
      .mockResolvedValueOnce({ status: 'ok', data: 5 })
      .mockResolvedValueOnce({ status: 'ok', data: 15 })

    const state = fixture({
      path: '/repo-a',
      snapshot: 'snap-1',
      indexedCount: 100,
      worktrees: [worktree('/a', 'head-a')],
    })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(commands.getCommitPosition).toHaveBeenLastCalledWith('/repo-a', 'snap-1', 'head-a')
    expect(state.groups.value).toEqual([{ commitPosition: 5, worktrees: [worktree('/a', 'head-a')] }])

    state.path.value = '/repo-b'
    await settle()

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(commands.getCommitPosition).toHaveBeenLastCalledWith('/repo-b', 'snap-1', 'head-a')
    expect(state.groups.value).toEqual([{ commitPosition: 15, worktrees: [worktree('/a', 'head-a')] }])
    state.scope.stop()
  })

  it('prunes cache, seen, and pending retries when worktrees are removed and preserves positive cache', async () => {
    let resolveHeadC!: (value: { status: 'ok'; data: number }) => void
    const pendingC = new Promise<{ status: 'ok'; data: number }>(resolve => {
      resolveHeadC = resolve
    })

    commands.getCommitPosition.mockImplementation((_path: string, _snapshot: string, sha: string) => {
      if (sha === 'head-a') return Promise.resolve({ status: 'ok', data: 10 })
      if (sha === 'head-b') return Promise.resolve({ status: 'ok', data: null })
      if (sha === 'head-c') return pendingC
      return Promise.resolve({ status: 'ok', data: 99 })
    })

    const state = fixture({
      indexedCount: 100,
      isComplete: false,
      worktrees: [worktree('/a', 'head-a'), worktree('/b', 'head-b'), worktree('/c', 'head-c')],
    })
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(3)
    expect(state.groups.value).toEqual([{ commitPosition: 10, worktrees: [worktree('/a', 'head-a')] }])

    state.worktrees.value = [worktree('/a', 'head-a')]
    await settle()

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(3)
    expect(state.groups.value).toEqual([{ commitPosition: 10, worktrees: [worktree('/a', 'head-a')] }])

    resolveHeadC({ status: 'ok', data: 30 })
    await settle()
    expect(state.groups.value).toEqual([{ commitPosition: 10, worktrees: [worktree('/a', 'head-a')] }])

    commands.getCommitPosition.mockClear()
    state.indexedCount.value = 200
    await settle()
    expect(commands.getCommitPosition).not.toHaveBeenCalled()
    expect(state.groups.value).toEqual([{ commitPosition: 10, worktrees: [worktree('/a', 'head-a')] }])

    commands.getCommitPosition.mockResolvedValueOnce({ status: 'ok', data: 25 })
    state.worktrees.value = [worktree('/a', 'head-a'), worktree('/b', 'head-b')]
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(commands.getCommitPosition).toHaveBeenLastCalledWith('/repo', 'snap-1', 'head-b')
    expect(state.groups.value).toEqual([
      { commitPosition: 10, worktrees: [worktree('/a', 'head-a')] },
      { commitPosition: 25, worktrees: [worktree('/b', 'head-b')] },
    ])
    state.scope.stop()
  })

  it('does not launch queued lookups or report errors when disposed while requests are in flight', async () => {
    let resolveFirst!: (value: { status: 'ok'; data: number }) => void
    let rejectSecond!: (reason: Error) => void
    const first = new Promise<{ status: 'ok'; data: number }>(resolve => {
      resolveFirst = resolve
    })
    const second = new Promise<{ status: 'ok'; data: number }>((_resolve, reject) => {
      rejectSecond = reject
    })

    commands.getCommitPosition
      .mockReturnValueOnce(first)
      .mockReturnValueOnce(second)
      .mockResolvedValueOnce({ status: 'ok', data: 3 })

    const state = fixture({
      indexedCount: 100,
      worktrees: [worktree('/a', 'head-a'), worktree('/b', 'head-b'), worktree('/c', 'head-c')],
    })
    await settle()

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)

    state.scope.stop()

    resolveFirst({ status: 'ok', data: 1 })
    rejectSecond(new Error('Network failure'))
    await settle()
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.report).not.toHaveBeenCalled()
  })
})
