import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import { FlowApiError } from '@/api/flows'
import { FLOW_COPY, FLOW_WORKSPACE_FAILURE_IDENTITY } from '@/constants/flows'
import { useFlowWorkspaceOperationsStore } from '@/stores/flowWorkspaceOperations'
import { useMessagesStore } from '@/stores/messages'

beforeEach(() => { setActivePinia(createPinia()) })

describe('flow workspace operation failures', () => {
  it.each(['constructor', 'toString', '__proto__'])('uses fallback copy for inherited IPC code %s', async code => {
    const reason = new FlowApiError({ code, message: 'untrusted text' } as never)
    await expect(useFlowWorkspaceOperationsStore().run('/repo', FLOW_WORKSPACE_FAILURE_IDENTITY.operation,
      () => true, () => Promise.reject(reason))).rejects.toBe(reason)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ severity: 'error', text: FLOW_COPY.operationFailed, count: 1 })
    expect(typeof messages[0].text).toBe('string')
  })
})
