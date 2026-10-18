import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'

import { useLocalCloneWindow } from '@/composables/useLocalCloneWindow'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_LISTENER_TASK_KEY } from '@/constants/localClone'
import { LOCAL_CLONE_PROGRESS_EVENT } from '@/constants/remoteClone'
import { useLocalCloneStore } from '@/stores/localClone'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const mocks = vi.hoisted(() => ({ listen: vi.fn(), unlisten: vi.fn(), startLocalClone: vi.fn(), cancelLocalClone: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: mocks.listen }) }))
vi.mock('@/types/generated/bindings', () => ({
  commands: { startLocalClone: mocks.startLocalClone, cancelLocalClone: mocks.cancelLocalClone },
}))

const JOB = 'local-clone-fixture-one'
let callbacks: Map<string, (event: { payload: unknown }) => void>
let wrapper: VueWrapper | undefined

function emit(name: string, payload: unknown): void { callbacks.get(name)?.({ payload }) }

function deferred<T>() {
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((_resolve, rejectPromise) => { reject = rejectPromise })
  return { promise, reject }
}

function setup(pinia = createPinia()) {
  const clones = useLocalCloneStore(pinia)
  const subscribeProgress = vi.spyOn(clones, 'subscribeProgress')
  wrapper = mount(defineComponent({ setup() { useLocalCloneWindow(); return () => null } }), { global: { plugins: [pinia] } })
  return { clones, pinia, subscribeProgress }
}

function seedCloneJob(clones: ReturnType<typeof useLocalCloneStore>): void {
  clones.jobs[JOB] = {
    jobId: JOB, url: 'https://example.com/org/repo.git', destination: '/srv/repo',
    status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
    headOid: null, failure: null, failureDetail: null,
  }
}

beforeEach(() => {
  mocks.startLocalClone.mockReset()
  mocks.cancelLocalClone.mockReset()
  mocks.unlisten.mockReset()
  callbacks = new Map()
  mocks.listen.mockReset().mockImplementation((name, handler) => {
    callbacks.set(name, handler)
    return Promise.resolve(mocks.unlisten)
  })
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks() })

describe('useLocalCloneWindow', () => {
  it('subscribes to the local-clone-progress event once mounted', async () => {
    setup()
    await flushPromises()
    expect(mocks.listen).toHaveBeenCalledWith(LOCAL_CLONE_PROGRESS_EVENT, expect.any(Function))
  })

  it('applies a valid event and drops an invalid one', async () => {
    const { clones } = setup()
    await flushPromises()
    seedCloneJob(clones)
    emit(LOCAL_CLONE_PROGRESS_EVENT, { not: 'a valid event' })
    await flushPromises()
    expect(clones.jobFor(JOB)?.status).toBe('starting')
    emit(LOCAL_CLONE_PROGRESS_EVENT, {
      jobId: JOB, update: { kind: 'progress', value: { stage: 'counting', completedUnits: 5, totalUnits: 10 } },
    })
    await flushPromises()
    const job = clones.jobFor(JOB)
    expect(job?.status).toBe('running')
    expect(job?.stage).toBe('counting')
    expect(job?.completedUnits).toBe(5)
  })

  it('releases the listener on unmount', async () => {
    setup()
    await flushPromises()
    wrapper!.unmount()
    wrapper = undefined
    await flushPromises()
    expect(mocks.unlisten).toHaveBeenCalledTimes(1)
  })

  it('publishes one listener setup failure and records a failed Background job', async () => {
    mocks.listen.mockReset().mockRejectedValue(new Error('listen failed'))
    const { pinia, subscribeProgress } = setup()
    await flushPromises()
    expect(subscribeProgress).toHaveBeenCalledOnce()
    const messages = useMessagesStore(pinia).items.filter(item => item.text === LOCAL_CLONE_COPY.notificationsUnavailable)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
    const tasks = useBackgroundTasksStore(pinia)
    const failures = tasks.failures.filter(item => item.identityKey === LOCAL_CLONE_LISTENER_TASK_KEY)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.message).toBe(LOCAL_CLONE_COPY.notificationsUnavailable)
    expect(tasks.completed.filter(item => item.identityKey === LOCAL_CLONE_LISTENER_TASK_KEY && item.outcome === 'failed')).toHaveLength(1)
  })

  it('ignores a listener setup failure after unmount when a new listener succeeds', async () => {
    const staleRegistration = deferred<() => void>()
    const pinia = createPinia()
    mocks.listen.mockReset().mockImplementation((name, handler) => {
      callbacks.set(name, handler)
      return Promise.resolve(mocks.unlisten)
    }).mockReturnValueOnce(staleRegistration.promise)
    setup(pinia)
    const staleWrapper = wrapper
    staleWrapper!.unmount()
    wrapper = undefined

    setup(pinia)
    await flushPromises()
    staleRegistration.reject(new Error('stale listen failed'))
    await flushPromises()

    expect(mocks.listen).toHaveBeenCalledTimes(2)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  })
})
