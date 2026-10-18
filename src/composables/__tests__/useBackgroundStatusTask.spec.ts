import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick, ref } from 'vue'

import { useBackgroundStatusRequest, useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

enableAutoUnmount(afterEach)

function fixture() {
  const pinia = createPinia()
  const store = useBackgroundTasksStore(pinia)
  const busy = ref(false)
  const path = ref('/first')
  const failure = ref<string | null>(null)
  const begin = vi.spyOn(store, 'begin')
  const settle = vi.spyOn(store, 'settle')
  const fail = vi.spyOn(store, 'fail')
  const abandon = vi.spyOn(store, 'abandon')
  const wrapper = mount(defineComponent({
    setup() {
      useBackgroundStatusTask({
        kind: 'component-progress', active: () => busy.value,
        repoPath: () => path.value, subject: () => 'Loading fixture', failure: () => failure.value,
      })
      return () => null
    },
  }), { global: { plugins: [pinia] } })
  return { store, busy, path, failure, begin, settle, fail, abandon, wrapper }
}

it('registers and settles exactly one task across a successful status interval', async () => {
  const flow = fixture()
  flow.busy.value = true
  await nextTick()
  expect(flow.begin).toHaveBeenCalledTimes(1)
  expect(flow.store.tasks).toHaveLength(1)
  flow.busy.value = false
  await nextTick()
  expect(flow.settle).toHaveBeenCalledTimes(1)
  expect(flow.store.tasks).toHaveLength(0)
})

it('registers and fails exactly one task across a failed status interval', async () => {
  const flow = fixture()
  flow.busy.value = true
  flow.failure.value = 'Unavailable'
  flow.busy.value = false
  await nextTick()
  expect(flow.begin).toHaveBeenCalledTimes(1)
  expect(flow.fail).toHaveBeenCalledTimes(1)
  expect(flow.store.tasks).toHaveLength(0)
  expect(flow.store.failures).toHaveLength(1)
})

it('settles a completed interval before starting another with the same key', async () => {
  const flow = fixture()
  flow.busy.value = true
  const first = flow.store.tasks[0]!.id
  flow.busy.value = false
  expect(flow.settle).toHaveBeenCalledWith(first)
  expect(flow.store.tasks).toHaveLength(0)

  flow.busy.value = true
  const second = flow.store.tasks[0]!.id
  expect(second).not.toBe(first)
  expect(flow.begin).toHaveBeenCalledTimes(2)
  await nextTick()
  expect(flow.store.tasks.map(task => task.id)).toEqual([second])

  flow.busy.value = false
  expect(flow.settle).toHaveBeenCalledWith(second)
  expect(flow.settle).toHaveBeenCalledTimes(2)
  expect(flow.store.tasks).toHaveLength(0)
})

it('abandons a superseded task and its successor on unmount', async () => {
  const flow = fixture()
  flow.busy.value = true
  flow.path.value = '/second'
  await nextTick()
  expect(flow.begin).toHaveBeenCalledTimes(2)
  expect(flow.abandon).toHaveBeenCalledTimes(1)
  expect(flow.store.tasks).toHaveLength(1)
  flow.wrapper.unmount()
  expect(flow.abandon).toHaveBeenCalledTimes(2)
  expect(flow.store.tasks).toHaveLength(0)
})

it('leaves a superseded status request loading and abandons its task', async () => {
  const pinia = createPinia()
  const store = useBackgroundTasksStore(pinia)
  const abandon = vi.spyOn(store, 'abandon')
  const request = vi.fn().mockRejectedValue({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older request was superseded' })
  const wrapper = mount(defineComponent({
    setup() {
      const status = useBackgroundStatusRequest({ kind: 'component-progress', subject: () => 'Loading fixture',
        identityKey: () => '/first', request, unavailable: null, failureMessage: 'Unavailable' })
      status.reload()
      return () => h('div', { 'data-phase': status.phase.value })
    },
  }), { global: { plugins: [pinia] } })
  await flushPromises()
  expect(request).toHaveBeenCalledOnce()
  expect(wrapper.attributes('data-phase')).toBe('loading')
  expect(abandon).toHaveBeenCalledOnce()
  expect(store.tasks).toHaveLength(0)
  expect(store.failures).toHaveLength(0)
})

it('records a request failure without publishing it from generic background tracking', async () => {
  const pinia = createPinia()
  const tasks = useBackgroundTasksStore(pinia)
  const createStatusRequest = vi.spyOn(tasks, 'createStatusRequest')
  const request = vi.fn().mockRejectedValue(new Error('offline'))
  const wrapper = mount(defineComponent({
    setup() {
      const status = useBackgroundStatusRequest({ kind: 'component-progress', subject: () => 'Loading fixture',
        identityKey: () => '/first', request, unavailable: null, failureMessage: 'Unavailable' })
      status.reload()
      return () => h('div', { 'data-phase': status.phase.value })
    },
  }), { global: { plugins: [pinia] } })
  await flushPromises()
  expect(createStatusRequest).toHaveBeenCalledOnce()
  const messages = useMessagesStore(pinia).items.filter(item => item.text === 'offline')
  expect(messages).toHaveLength(0)
  expect(tasks.failures.filter(failure => failure.message === 'offline')).toHaveLength(1)
  wrapper.unmount()
})
