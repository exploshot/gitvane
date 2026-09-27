import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useStacksStore } from '@/stores/stacks'
import type { StackReconciliation } from '@/types/generated/bindings'
import { diamondStackFixture } from '@/tests/support/stackFixtures'

const mocks = vi.hoisted(() => ({ reconcileStack: vi.fn() }))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})
const repoPath = '/qa/reconciliation'
const stack = diamondStackFixture()
const results: StackReconciliation[] = stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'inSync' } }))
beforeEach(() => { setActivePinia(createPinia()); vi.resetAllMocks() })

describe('stack reconciliation', () => {
  it('loads known outcomes through IPC', async () => {
    mocks.reconcileStack.mockResolvedValue({ status: 'ok', data: results })
    const store = useStacksStore()
    await store.reconcile(repoPath, stack)
    expect(mocks.reconcileStack).toHaveBeenCalledWith(repoPath, stack)
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toEqual(results)
  })

  it.each([[], [{ branchName: 'foreign', outcome: { kind: 'inSync' } }], results.map((row) => ({ ...row, outcome: { kind: 'invented' } })), results.map((row) => ({ ...row, outcome: { kind: 'parentMoved' } }))])('rejects incomplete or malformed results %#', async (data) => {
    mocks.reconcileStack.mockResolvedValue({ status: 'ok', data })
    const store = useStacksStore()
    store.repoState(repoPath).reconciliationByStack[stack.id] = results
    await store.reconcile(repoPath, stack)
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.code).toBe('validation')
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toBeUndefined()
  })

  it('clears previous outcomes while refreshing and after a failure', async () => {
    const store = useStacksStore()
    store.repoState(repoPath).reconciliationByStack[stack.id] = results
    let finish!: (value: unknown) => void
    mocks.reconcileStack.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const refresh = store.reconcile(repoPath, stack)
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toBeUndefined()
    finish({ status: 'error', error: { code: 'ipc', message: 'unavailable' } })
    await refresh
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toBeUndefined()
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.message).toBe('unavailable')
  })

  it('clears previous outcomes when reconciliation throws', async () => {
    const store = useStacksStore()
    store.repoState(repoPath).reconciliationByStack[stack.id] = results
    mocks.reconcileStack.mockRejectedValueOnce(new Error('transport failed'))
    await store.reconcile(repoPath, stack)
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toBeUndefined()
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]?.message).toContain('transport failed')
  })

  it.each(['error', 'malformed', 'throw'])('ignores an older %s failure after a newer success', async (failure) => {
    let finish!: (value: unknown) => void
    let reject!: (reason: unknown) => void
    mocks.reconcileStack.mockReturnValueOnce(new Promise((resolve, fail) => { finish = resolve; reject = fail }))
    const store = useStacksStore()
    const first = store.reconcile(repoPath, stack)
    mocks.reconcileStack.mockResolvedValueOnce({ status: 'ok', data: results })
    await store.reconcile(repoPath, stack)
    if (failure === 'throw') reject(new Error('old failure'))
    else finish(failure === 'error'
      ? { status: 'error', error: { code: 'ipc', message: 'old failure' } }
      : { status: 'ok', data: [] })
    await first
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toEqual(results)
    expect(store.stateFor(repoPath).reconciliationErrors[stack.id]).toBeUndefined()
  })

  it('discards an older response after a newer refresh', async () => {
    let finish!: (value: unknown) => void
    mocks.reconcileStack.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const store = useStacksStore()
    const first = store.reconcile(repoPath, stack)
    const newer = results.map((row) => ({ ...row, outcome: { kind: 'orphaned' } }))
    mocks.reconcileStack.mockResolvedValueOnce({ status: 'ok', data: newer })
    await store.reconcile(repoPath, stack)
    finish({ status: 'ok', data: results })
    await first
    expect(store.stateFor(repoPath).reconciliationByStack[stack.id]).toEqual(newer)
  })
})
