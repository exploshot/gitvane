import { describe, expect, it, vi } from 'vitest'

import { trackFeedbackTask } from '@/stores/backgroundTasks'
import type { BackgroundTaskStart } from '@/stores/backgroundTasks'

function taskStore() {
  return {
    begin: vi.fn(() => 1),
    settle: vi.fn(),
    fail: vi.fn(),
    abandon: vi.fn(),
  }
}

const start: BackgroundTaskStart = { kind: 'component-progress', subject: 'Feedback', phase: 'running' }

describe('trackFeedbackTask', () => {
  it('settles successful work', async () => {
    const tasks = taskStore()
    const result = await trackFeedbackTask(tasks as never, start, async () => ({ status: 'ok' as const, data: 'loaded' }), {
      isCurrent: () => true,
      caught: () => 'Failure',
      onFailure: vi.fn(),
    })

    expect(result).toEqual({ kind: 'completed', value: 'loaded' })
    expect(tasks.begin).toHaveBeenCalledWith(start)
    expect(tasks.settle).toHaveBeenCalledWith(1)
    expect(tasks.fail).not.toHaveBeenCalled()
  })

  it('records returned failures without publishing a second message', async () => {
    const tasks = taskStore()
    const onFailure = vi.fn()
    const result = await trackFeedbackTask(tasks as never, start, async () => ({
      status: 'error' as const, error: { code: 'provider', message: 'Unavailable' },
    }), {
      isCurrent: () => true,
      caught: () => 'Failure',
      onFailure,
    })

    expect(result).toEqual({ kind: 'failed' })
    // see NGG-1964
    expect(tasks.fail).toHaveBeenCalledWith(1, 'Unavailable', null, false, 'provider')
    expect(onFailure).toHaveBeenCalledWith('Unavailable')
    expect(tasks.settle).not.toHaveBeenCalled()
  })

  it('abandons superseded work', async () => {
    const tasks = taskStore()
    const result = await trackFeedbackTask(tasks as never, start, async () => ({ status: 'ok' as const, data: 'late' }), {
      isCurrent: () => false,
      caught: () => 'Failure',
      onFailure: vi.fn(),
    })

    expect(result).toEqual({ kind: 'superseded' })
    expect(tasks.abandon).toHaveBeenCalledWith(1)
    expect(tasks.settle).not.toHaveBeenCalled()
    expect(tasks.fail).not.toHaveBeenCalled()
  })

  it('records thrown failures with the caller message', async () => {
    const tasks = taskStore()
    const onFailure = vi.fn()
    const result = await trackFeedbackTask(tasks as never, start, async () => {
      throw new Error('connection closed')
    }, {
      isCurrent: () => true,
      caught: () => 'Submission uncertain',
      onFailure,
    })

    expect(result).toEqual({ kind: 'failed' })
    // see NGG-1964
    expect(tasks.fail).toHaveBeenCalledWith(1, 'Submission uncertain', null, false, undefined)
    expect(onFailure).toHaveBeenCalledWith('Submission uncertain')
  })
})
