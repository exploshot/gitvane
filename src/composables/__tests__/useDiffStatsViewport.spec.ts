import { afterEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'

import { useDiffStatsViewport } from '@/composables/useDiffStatsViewport'

afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers() })

describe('diff count viewport priority', () => {
  it('prioritizes only rows intersecting the inspector viewport and follows scroll', async () => {
    vi.useFakeTimers()
    const element = document.createElement('div')
    const above = document.createElement('button')
    const visible = document.createElement('button')
    const below = document.createElement('button')
    above.dataset.commitFilePath = 'above.ts'
    visible.dataset.commitFilePath = 'visible.ts'
    below.dataset.commitFilePath = 'below.ts'
    element.append(above, visible, below)
    vi.spyOn(element, 'getBoundingClientRect').mockReturnValue({ top: 0, bottom: 100 } as DOMRect)
    vi.spyOn(above, 'getBoundingClientRect').mockReturnValue({ top: -30, bottom: -10 } as DOMRect)
    vi.spyOn(visible, 'getBoundingClientRect').mockReturnValue({ top: 10, bottom: 30 } as DOMRect)
    const belowPosition = vi.spyOn(below, 'getBoundingClientRect').mockReturnValue({ top: 120, bottom: 140 } as DOMRect)
    const container = ref<HTMLElement | null>(null)
    const prioritize = vi.fn()
    const scope = effectScope()
    scope.run(() => useDiffStatsViewport(container, prioritize))
    container.value = element
    await nextTick()
    await vi.advanceTimersByTimeAsync(20)
    expect(prioritize).toHaveBeenLastCalledWith(['visible.ts'])
    belowPosition.mockReturnValue({ top: 50, bottom: 70 } as DOMRect)
    element.dispatchEvent(new Event('scroll'))
    await vi.advanceTimersByTimeAsync(20)
    expect(prioritize).toHaveBeenLastCalledWith(['visible.ts', 'below.ts'])
    expect(prioritize).toHaveBeenCalledTimes(2)
    scope.stop()
  })
})
