import { computed, onBeforeUnmount, ref } from 'vue'
import type { HistoryReorderDrop } from '@/composables/historyReorder'
import { HISTORY_REORDER_COPY, HISTORY_REORDER_DRAG_DATA, HISTORY_REORDER_TOP_HALF } from '@/constants/historyReorder'

interface HistoryReorderTarget {
  sha: string
  position: number
  before: boolean
}

interface HistoryReorderRow {
  sha: string
  position: number
}

interface HistoryReorderDragOptions {
  getContainer: () => HTMLElement | null
  getContentY: (event: DragEvent, container: HTMLElement) => number
  getRow: (index: number) => HistoryReorderRow | null
  rowHeight: number
  getReorderReason: () => string | null
  isReorderable: (sha: string) => boolean
  emit: (drop: HistoryReorderDrop) => void
}

export function useHistoryReorderDrag(options: HistoryReorderDragOptions) {
  const source = ref<string | null>(null)
  const target = ref<HistoryReorderTarget | null>(null)
  const controlHeld = ref(false)
  const reason = computed(() => {
    if (source.value === null) return null
    if (!controlHeld.value) return HISTORY_REORDER_COPY.holdControl
    const reorderReason = options.getReorderReason()
    if (reorderReason !== null) return reorderReason
    return !options.isReorderable(source.value) || target.value !== null && !options.isReorderable(target.value.sha)
      ? HISTORY_REORDER_COPY.boundary : null
  })

  function onDragEnd(): void {
    source.value = null
    target.value = null
    controlHeld.value = false
    window.removeEventListener('dragend', onDragEnd)
    window.removeEventListener('drop', onDragEnd)
  }

  function onDragStart(event: DragEvent): void {
    const eventTarget = event.target
    const element = eventTarget instanceof Element ? eventTarget : null
    const row = element?.closest<HTMLElement>('[data-commit-row]')
    const sha = row?.dataset.commitSha
    if (!event.ctrlKey || sha === undefined || element !== null && element.closest('[data-ref-column]') !== null) {
      onDragEnd()
      event.preventDefault()
      return
    }
    source.value = sha
    controlHeld.value = true
    event.dataTransfer?.setData(HISTORY_REORDER_DRAG_DATA, sha)
    if (event.dataTransfer !== null) event.dataTransfer.effectAllowed = 'move'
    window.addEventListener('dragend', onDragEnd)
    window.addEventListener('drop', onDragEnd)
  }

  function onDragOver(event: DragEvent): void {
    const container = options.getContainer()
    if (source.value === null || container === null) return
    event.preventDefault()
    controlHeld.value = event.ctrlKey
    const y = options.getContentY(event, container)
    const index = Math.floor(y / options.rowHeight)
    const row = options.getRow(index)
    target.value = row === null ? null : {
      ...row,
      before: y / options.rowHeight - index < HISTORY_REORDER_TOP_HALF,
    }
    if (event.dataTransfer !== null) event.dataTransfer.dropEffect = reason.value === null && target.value !== null ? 'move' : 'none'
  }

  function onDrop(event: DragEvent): void {
    if (source.value === null) return
    onDragOver(event)
    event.preventDefault()
    const dropTarget = target.value
    if (dropTarget !== null && reason.value === null && dropTarget.sha !== source.value) {
      options.emit({ sourceSha: source.value, targetSha: dropTarget.sha, before: dropTarget.before })
    }
    onDragEnd()
  }

  onBeforeUnmount(onDragEnd)

  return { source, target, reason, onDragStart, onDragOver, onDrop, onDragEnd }
}
