import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { defineComponent, h } from 'vue'
import { expect, it } from 'vitest'

import { schedulerFailureMessage } from '@/composables/componentFailureRouting'
import { FLOW_COPY, FLOW_WORKSPACE_FAILURE_IDENTITY } from '@/constants/flows'
import { useFlowWorkspaceOperationsStore } from '@/stores/flowWorkspaceOperations'
import { useMessagesStore } from '@/stores/messages'

it('publishes a flow failure from the operation action with the consumer mounted', async () => {
  const pinia = createPinia()
  const operations = useFlowWorkspaceOperationsStore(pinia)
  const messages = useMessagesStore(pinia)
  const host = defineComponent({
    setup() {
      const run = async () => {
        try {
          await operations.run('/repo', FLOW_WORKSPACE_FAILURE_IDENTITY.operation, () => true,
            async () => { throw new Error('failed') })
        } catch {
          return
        }
      }
      return () => h('button', { onClick: run }, 'Run')
    },
  })
  const wrapper = mount(host, { global: { plugins: [pinia] } })
  expect(schedulerFailureMessage({ code: 'scheduler_saturated', message: 'busy' })).toBe('busy')
  await wrapper.get('button').trigger('click')
  await flushPromises()
  const failures = messages.items.filter(item => item.identity.kind === 'component-progress')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.text).toBe(FLOW_COPY.operationFailed)
  expect(failures[0]?.count).toBe(1)
  wrapper.unmount()
})
