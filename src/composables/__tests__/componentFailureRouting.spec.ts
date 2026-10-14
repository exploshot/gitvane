import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'
import { reportComponentFailure, schedulerFailureMessage } from '@/composables/componentFailureRouting'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

describe('component failure routing', () => {
  it('publishes scheduler saturation and records one named failure', () => {
    setActivePinia(createPinia())
    const tasks = useBackgroundTasksStore()
    const record = vi.spyOn(tasks, 'recordFailure')
    expect(schedulerFailureMessage({ code: 'scheduler_saturated', message: 'busy' })).toBe('busy')
    expect(schedulerFailureMessage({ code: 'ipc', message: 'failed' })).toBe('failed')
    reportComponentFailure(tasks, { repoPath: '/repo', subject: 'stack', identityKey: 'branch' }, 'failed')
    expect(record).toHaveBeenCalledTimes(1)
    expect(record).toHaveBeenCalledWith({ kind: 'component-progress', repoPath: '/repo', subject: 'stack', identityKey: 'branch' }, 'failed', null)
  })
})
