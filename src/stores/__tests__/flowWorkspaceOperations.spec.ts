import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { FlowApiError } from '@/api/flows'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowWorkspaceOperationsStore } from '@/stores/flowWorkspaceOperations'
import { useMessagesStore } from '@/stores/messages'

const listFlows = vi.hoisted(() => vi.fn())
vi.mock('@/api/flows', async importOriginal => ({
  ...(await importOriginal<typeof import('@/api/flows')>()),
  listFlows,
}))

beforeEach(() => {
  setActivePinia(createPinia())
  listFlows.mockReset()
})

describe('flow workspace operation failures', () => {
  it.each(['constructor', 'toString', '__proto__'])('uses fallback copy for inherited IPC code %s', async code => {
    const reason = new FlowApiError({ code, message: 'untrusted text' } as never)
    listFlows.mockRejectedValueOnce(reason)
    await expect(useFlowWorkspaceOperationsStore().listLibrary('/repo', () => true)).rejects.toBe(reason)
    expect(listFlows).toHaveBeenCalledOnce()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ severity: 'error', text: FLOW_COPY.operationFailed, count: 1 })
    expect(typeof messages[0].text).toBe('string')
  })
})
