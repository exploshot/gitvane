import { defineComponent, h } from 'vue'
import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type { HistoryReorderDrop } from '@/composables/historyReorder'
import { useHistoryReorderDrag } from '@/composables/useHistoryReorderDrag'

function setupDrag() {
  const emitted = vi.fn<(drop: HistoryReorderDrop) => void>()
  let drag: ReturnType<typeof useHistoryReorderDrag>
  const wrapper = mount(defineComponent({
    setup() {
      drag = useHistoryReorderDrag({
        getContainer: () => document.createElement('div'),
        getContentY: event => event.clientY,
        getRow: index => index === 1 ? { sha: 'target', position: 10 } : null,
        rowHeight: 10,
        getReorderReason: () => null,
        isReorderable: () => true,
        emit: emitted,
      })
      return () => h('div')
    },
  }))
  return { wrapper, drag: drag!, emitted }
}

function dragEvent(target: EventTarget, values: Partial<DragEvent> = {}): DragEvent {
  return {
    target,
    ctrlKey: true,
    clientY: 16,
    dataTransfer: { setData: vi.fn(), effectAllowed: 'none', dropEffect: 'none' },
    preventDefault: vi.fn(),
    ...values,
  } as unknown as DragEvent
}

function commitTarget(): HTMLElement {
  const row = document.createElement('div')
  row.dataset.commitRow = ''
  row.dataset.commitSha = 'source'
  const child = document.createElement('span')
  row.append(child)
  return child
}

describe('useHistoryReorderDrag', () => {
  it('emits a distinct permitted target and removes window listeners after drop', () => {
    const { wrapper, drag, emitted } = setupDrag()
    const remove = vi.spyOn(window, 'removeEventListener')
    drag.onDragStart(dragEvent(commitTarget()))
    drag.onDrop(dragEvent(commitTarget()))

    expect(emitted).toHaveBeenCalledWith({ sourceSha: 'source', targetSha: 'target', before: false })
    expect(remove).toHaveBeenCalledWith('dragend', drag.onDragEnd)
    expect(remove).toHaveBeenCalledWith('drop', drag.onDragEnd)
    wrapper.unmount()
    remove.mockRestore()
  })

  it('refuses ref-column starts and prevents the browser drag', () => {
    const { wrapper, drag } = setupDrag()
    const refColumn = document.createElement('div')
    refColumn.dataset.refColumn = ''
    const child = document.createElement('span')
    refColumn.append(child)
    const event = dragEvent(child)
    drag.onDragStart(event)

    expect(event.preventDefault).toHaveBeenCalled()
    expect(drag.source.value).toBeNull()
    wrapper.unmount()
  })

  it('removes window listeners after cancel and unmount', () => {
    const cancel = setupDrag()
    const remove = vi.spyOn(window, 'removeEventListener')
    cancel.drag.onDragStart(dragEvent(commitTarget()))
    window.dispatchEvent(new Event('dragend'))
    expect(remove).toHaveBeenCalledWith('dragend', cancel.drag.onDragEnd)
    expect(remove).toHaveBeenCalledWith('drop', cancel.drag.onDragEnd)
    cancel.wrapper.unmount()

    remove.mockClear()
    const unmount = setupDrag()
    unmount.drag.onDragStart(dragEvent(commitTarget()))
    unmount.wrapper.unmount()
    expect(remove).toHaveBeenCalledWith('dragend', unmount.drag.onDragEnd)
    expect(remove).toHaveBeenCalledWith('drop', unmount.drag.onDragEnd)
    remove.mockRestore()
  })
})
