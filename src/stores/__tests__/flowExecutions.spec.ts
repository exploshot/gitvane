import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useFlowExecutionsStore } from '@/stores/flowExecutions'
import type { FlowExecution } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  approveFlowExecution: vi.fn(), rejectFlowExecution: vi.fn(), stopFlowExecution: vi.fn(),
}))

vi.mock('@/api/flows', () => commands)

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(commands)) command.mockReset()
})

describe('flow execution decisions', () => {
  it.each([
    ['approve', 'approveFlowExecution', 'running'],
    ['reject', 'rejectFlowExecution', 'rejected'],
  ] as const)('%s updates the selected execution from the runtime result', async (action, method, state) => {
    const store = useFlowExecutionsStore()
    const before = { id: 'execution-1', revision: 4, state: 'waiting_review' } as FlowExecution
    const after = { ...before, revision: 5, state } as FlowExecution
    store.executionList = { phase: 'available', executions: [before] }
    commands[method].mockResolvedValue(after)

    await expect(store.decide(action, before.id, before.revision)).resolves.toEqual(after)

    expect(commands[method]).toHaveBeenCalledWith('execution-1', 4, null)
    expect(store.executionList.phase).toBe('available')
    if (store.executionList.phase === 'available') {
      expect(store.executionList.executions.length).toBeGreaterThan(0)
      expect(store.executionList.executions[0]).toEqual(after)
    }
  })

  it.each([
    ['approve', 'approveFlowExecution'],
    ['reject', 'rejectFlowExecution'],
    ['stop', 'stopFlowExecution'],
  ] as const)('%s forwards the selected remote repository', async (action, method) => {
    const store = useFlowExecutionsStore()
    const execution = { id: 'execution-1', revision: 4 } as FlowExecution
    const repoPath = 'remote://daemon/session/repository'
    commands[method].mockResolvedValue(execution)

    await expect(store.decide(action, execution.id, execution.revision, repoPath)).resolves.toEqual(execution)

    expect(commands[method]).toHaveBeenCalledWith(execution.id, execution.revision, repoPath)
  })
})
