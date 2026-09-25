import { afterEach, describe, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'

import { useDebouncedFn } from '@/composables/useDebouncedFn'

const WAIT_MS = 25

afterEach(() => { vi.useRealTimers() })

describe('useDebouncedFn', () => {
  it('runs only the latest arguments after the delay', () => {
    vi.useFakeTimers()
    const scope = effectScope()
    const callback = vi.fn()
    const debounced = scope.run(() => useDebouncedFn(callback, WAIT_MS))!

    debounced.run('first')
    vi.advanceTimersByTime(WAIT_MS - 1)
    debounced.run('second')
    vi.advanceTimersByTime(WAIT_MS - 1)
    expect(callback).not.toHaveBeenCalled()
    vi.advanceTimersByTime(1)
    expect(callback).toHaveBeenCalledTimes(1)
    expect(callback).toHaveBeenCalledWith('second')
    scope.stop()
  })

  it('cancels pending calls explicitly and when its scope ends', () => {
    vi.useFakeTimers()
    const scope = effectScope()
    const callback = vi.fn()
    const debounced = scope.run(() => useDebouncedFn(callback, WAIT_MS))!

    debounced.run('cancelled')
    debounced.cancel()
    vi.advanceTimersByTime(WAIT_MS)
    expect(callback).not.toHaveBeenCalled()

    debounced.run('disposed')
    scope.stop()
    vi.advanceTimersByTime(WAIT_MS)
    expect(callback).not.toHaveBeenCalled()
  })
})
