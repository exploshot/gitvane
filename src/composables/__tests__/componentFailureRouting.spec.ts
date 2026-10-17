import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { defineComponent, nextTick, ref } from 'vue'
import { expect, it, vi } from 'vitest'

import { schedulerFailureMessage, useComponentErrorRouting } from '@/composables/componentFailureRouting'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

it('routes one failure through the background task store with the full consumer mounted', async () => {
  const pinia = createPinia()
  const tasks = useBackgroundTasksStore(pinia)
  const messages = useMessagesStore(pinia)
  const observeComponentFailure = vi.spyOn(tasks, 'observeComponentFailure')
  const failure = ref<string | null>(null)
  const host = defineComponent({
    setup() {
      useComponentErrorRouting(failure, tasks, () => ({
        repoPath: '/repo', subject: 'flow', identityKey: 'validation',
      }))
      return () => null
    },
  })
  const wrapper = mount(host, { global: { plugins: [pinia] } })
  expect(schedulerFailureMessage({ code: 'scheduler_saturated', message: 'busy' })).toBe('busy')
  expect(observeComponentFailure).toHaveBeenCalledOnce()
  failure.value = 'failed'
  await nextTick()
  expect(messages.items.filter(item => item.text === 'failed')).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
  wrapper.unmount()
})
