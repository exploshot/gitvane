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

  it('measures only the rows near the visible range in a large list', async () => {
    vi.useFakeTimers()
    const element = document.createElement('div')
    const list = document.createElement('div')
    list.dataset.diffStatsList = ''
    element.append(list)
    vi.spyOn(element, 'getBoundingClientRect').mockReturnValue({ top: 0, bottom: 100 } as DOMRect)
    vi.spyOn(list, 'getBoundingClientRect').mockReturnValue({ top: 0, bottom: 100 } as DOMRect)
    const measured = vi.fn()
    for (let index = 0; index < 1000; index += 1) {
      const row = document.createElement('button')
      row.dataset.commitFilePath = `file-${index}`
      vi.spyOn(row, 'getBoundingClientRect').mockImplementation(() => {
        measured()
        return { top: index * 20 - 10000, bottom: index * 20 - 9980 } as DOMRect
      })
      list.append(row)
    }
    const container = ref<HTMLElement | null>(null)
    const prioritize = vi.fn()
    const scope = effectScope()
    scope.run(() => useDiffStatsViewport(container, prioritize))
    container.value = element
    await nextTick()
    await vi.advanceTimersByTimeAsync(20)
    expect(prioritize).toHaveBeenLastCalledWith(['file-500', 'file-501', 'file-502', 'file-503', 'file-504'])
    expect(measured.mock.calls.length).toBeLessThan(50)
    scope.stop()
  })

  it('shares one scan and scroll listener between subscribers of the same container', async () => {
    vi.useFakeTimers()
    const rowCount = 1000
    const visibleRows = 5
    const element = document.createElement('div')
    const list = document.createElement('div')
    list.dataset.diffStatsList = ''
    element.append(list)
    vi.spyOn(element, 'getBoundingClientRect').mockReturnValue({ top: 0, bottom: 100 } as DOMRect)
    vi.spyOn(list, 'getBoundingClientRect').mockReturnValue({ top: 0, bottom: 100 } as DOMRect)
    const measured = vi.fn()
    for (let index = 0; index < rowCount; index += 1) {
      const row = document.createElement('button')
      row.dataset.commitFilePath = `file-${index}`
      vi.spyOn(row, 'getBoundingClientRect').mockImplementation(() => {
        measured()
        return { top: index * 20 - 10000, bottom: index * 20 - 9980 } as DOMRect
      })
      list.append(row)
    }
    const queryRows = vi.spyOn(list, 'querySelectorAll')
    const addListener = vi.spyOn(element, 'addEventListener')
    const removeListener = vi.spyOn(element, 'removeEventListener')
    const container = ref<HTMLElement | null>(null)
    const first = vi.fn()
    const second = vi.fn()
    const firstScope = effectScope()
    const secondScope = effectScope()
    firstScope.run(() => useDiffStatsViewport(container, first))
    secondScope.run(() => useDiffStatsViewport(container, second))
    container.value = element
    await nextTick()
    await vi.advanceTimersByTimeAsync(20)
    expect(first).toHaveBeenLastCalledWith(['file-500', 'file-501', 'file-502', 'file-503', 'file-504'])
    expect(second).toHaveBeenLastCalledWith(['file-500', 'file-501', 'file-502', 'file-503', 'file-504'])
    expect(queryRows).toHaveBeenCalledTimes(1)
    expect(measured.mock.calls.length).toBeLessThanOrEqual(Math.ceil(Math.log2(rowCount)) + visibleRows + 1)
    expect(addListener.mock.calls.filter(([event]) => event === 'scroll')).toHaveLength(1)
    firstScope.stop()
    element.dispatchEvent(new Event('scroll'))
    await vi.advanceTimersByTimeAsync(20)
    expect(first).toHaveBeenCalledTimes(1)
    expect(second).toHaveBeenCalledTimes(2)
    expect(queryRows).toHaveBeenCalledTimes(2)
    secondScope.stop()
    expect(removeListener.mock.calls.filter(([event]) => event === 'scroll')).toHaveLength(1)
  })

  it('skips collapsed lists and clips rows to their own scroll viewport', async () => {
    vi.useFakeTimers()
    const element = document.createElement('div')
    const collapsed = document.createElement('div')
    const visibleList = document.createElement('div')
    collapsed.dataset.diffStatsList = ''
    collapsed.style.display = 'none'
    visibleList.dataset.diffStatsList = ''
    element.append(collapsed, visibleList)
    const hiddenRow = document.createElement('button')
    hiddenRow.dataset.commitFilePath = 'hidden.ts'
    collapsed.append(hiddenRow)
    const insideRow = document.createElement('button')
    insideRow.dataset.commitFilePath = 'inside.ts'
    visibleList.append(insideRow)
    const clippedRow = document.createElement('button')
    clippedRow.dataset.commitFilePath = 'clipped.ts'
    visibleList.append(clippedRow)
    vi.spyOn(element, 'getBoundingClientRect').mockReturnValue({ top: 0, bottom: 100 } as DOMRect)
    vi.spyOn(visibleList, 'getBoundingClientRect').mockReturnValue({ top: 20, bottom: 60 } as DOMRect)
    const hiddenMeasure = vi.spyOn(hiddenRow, 'getBoundingClientRect').mockReturnValue({ top: 30, bottom: 40 } as DOMRect)
    vi.spyOn(insideRow, 'getBoundingClientRect').mockReturnValue({ top: 30, bottom: 40 } as DOMRect)
    vi.spyOn(clippedRow, 'getBoundingClientRect').mockReturnValue({ top: 70, bottom: 80 } as DOMRect)
    const container = ref<HTMLElement | null>(null)
    const prioritize = vi.fn()
    const scope = effectScope()
    scope.run(() => useDiffStatsViewport(container, prioritize))
    container.value = element
    await nextTick()
    await vi.advanceTimersByTimeAsync(20)
    expect(prioritize).toHaveBeenCalledWith(['inside.ts'])
    expect(hiddenMeasure).not.toHaveBeenCalled()
    scope.stop()
  })
})
