import { defineStore } from 'pinia'
import { ref } from 'vue'
import { approveFlowExecution, rejectFlowExecution, stopFlowExecution } from '@/api/flows'
import type { FlowExecution } from '@/types/generated/bindings'

export type ExecutionListState = { phase: 'loading' }
  | { phase: 'available'; executions: FlowExecution[] }
  | { phase: 'unavailable'; reason: string }

export const useFlowExecutionsStore = defineStore('flowExecutions', () => {
  const executionList = ref<ExecutionListState>({ phase: 'loading' })

  async function decide(action: 'approve' | 'reject' | 'stop', id: string, revision: number,
    repoPath: string | null = null): Promise<FlowExecution> {
    const command = action === 'approve' ? approveFlowExecution
      : action === 'reject' ? rejectFlowExecution : stopFlowExecution
    const updated = await command(id, revision, repoPath)
    if (executionList.value.phase === 'available') {
      executionList.value = {
        phase: 'available',
        executions: executionList.value.executions.map(item => item.id === updated.id ? updated : item),
      }
    }
    return updated
  }

  return { executionList, decide }
})
