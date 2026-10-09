import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'
import { flushPromises } from '@vue/test-utils'

import { useIndexedCommitReveal } from '@/composables/useIndexedCommitReveal'
import { INDEX_RECOVERY_MS } from '@/composables/useIndexedHistory'
import { INDEX_COPY } from '@/constants/indexedHistory'

const commands = vi.hoisted(() => ({ getCommitPosition: vi.fn(), getCommitRange: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { vi.useRealTimers() })

function fixture(count = 600000, done = false) {
  const scope = effectScope()
  const path = ref<string | null>('/nixpkgs')
  const snapshot = ref<string | null>('snapshot-one')
  const indexedCount = ref(count)
  const complete = ref(done)
  const target = ref<{ sha: string } | null>({ sha: 'a'.repeat(40) })
  const reveal = vi.fn()
  const report = vi.fn()
  scope.run(() => useIndexedCommitReveal(path, snapshot, indexedCount, complete, target, reveal, report))
  return { scope, path, snapshot, indexedCount, complete, target, reveal, report }
}

async function settle(): Promise<void> { await nextTick(); await nextTick() }

describe('indexed commit reveal', () => {
  it('reveals position 500000 directly without fetching intervening ranges', async () => {
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 500000 })
    const state = fixture()
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(commands.getCommitPosition).toHaveBeenCalledWith('/nixpkgs', 'snapshot-one', 'a'.repeat(40))
    expect(state.reveal.mock.calls).toEqual([[500000]])
    expect(state.report).toHaveBeenLastCalledWith(null)
    state.indexedCount.value += 10000
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.reveal).toHaveBeenCalledTimes(1)
    expect(commands.getCommitRange).not.toHaveBeenCalled()
    state.scope.stop()
  })

  it('keeps the selection pending while the initial index is being prepared', async () => {
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 0 })
    const state = fixture(0)
    await settle()
    expect(commands.getCommitPosition).not.toHaveBeenCalled()
    expect(state.report).toHaveBeenLastCalledWith(null)
    state.indexedCount.value = 1
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.reveal.mock.calls).toEqual([[0]])
    state.scope.stop()
  })

  it('waits for count growth when the requested commit is not indexed yet', async () => {
    commands.getCommitPosition.mockResolvedValueOnce({ status: 'ok', data: null })
      .mockResolvedValueOnce({ status: 'ok', data: 150 })
    const state = fixture(100)
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.report).toHaveBeenLastCalledWith(null)
    expect(state.reveal).not.toHaveBeenCalled()
    state.indexedCount.value = 200
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.reveal.mock.calls).toEqual([[150]])
    state.scope.stop()
  })

  it.each(['selection', 'repository'] as const)('ignores an old response after the %s changes', async change => {
    let resolveOld!: (result: { status: 'ok'; data: number }) => void
    const old = new Promise<{ status: 'ok'; data: number }>(resolve => { resolveOld = resolve })
    commands.getCommitPosition.mockReturnValueOnce(old)
      .mockResolvedValueOnce({ status: 'ok', data: 22 })
    const state = fixture(100)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    if (change === 'selection') state.target.value = { sha: 'b'.repeat(40) }
    else { state.path.value = '/other-repository'; state.snapshot.value = 'snapshot-two' }
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.reveal).not.toHaveBeenCalled()
    resolveOld({ status: 'ok', data: 88 })
    await flushPromises()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(commands.getCommitPosition).toHaveBeenLastCalledWith(
      change === 'selection' ? '/nixpkgs' : '/other-repository',
      change === 'selection' ? 'snapshot-one' : 'snapshot-two',
      change === 'selection' ? 'b'.repeat(40) : 'a'.repeat(40),
    )
    expect(state.reveal.mock.calls).toEqual([[22]])
    state.scope.stop()
  })

  it('reports an error and retries after the recovery delay with a real position', async () => {
    commands.getCommitPosition.mockResolvedValueOnce({ status: 'error', error: { message: 'Index temporarily unavailable' } })
      .mockResolvedValueOnce({ status: 'ok', data: 24 })
    const state = fixture(100)
    await settle()
    expect(state.report).toHaveBeenLastCalledWith('Index temporarily unavailable')
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS - 1)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.reveal).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.reveal.mock.calls).toEqual([[24]])
    expect(state.report).toHaveBeenLastCalledWith(null)
    state.scope.stop()
  })

  it('reports a missing commit only once the index is complete', async () => {
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: null })
    const state = fixture(100)
    await settle()
    expect(state.report).toHaveBeenLastCalledWith(null)
    state.complete.value = true
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(state.report).toHaveBeenLastCalledWith(INDEX_COPY.commitNotInIndex)
    expect(state.reveal).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    state.scope.stop()
  })

  it('cancels recovery polling when its owning scope is disposed', async () => {
    commands.getCommitPosition.mockRejectedValue(new Error('Transport unavailable'))
    const state = fixture(100)
    await settle()
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.report).toHaveBeenLastCalledWith('Transport unavailable')
    state.scope.stop()
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * 2)
    expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
    expect(state.reveal).not.toHaveBeenCalled()
  })
})
