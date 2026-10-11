import { ref, watch } from 'vue'
import type { Ref } from 'vue'

import { readStoredJson, writeStoredJson } from '@/utils/storedJson'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import {
  REVIEW_DETAIL_PANE_COPY,
  REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX,
  REVIEW_DETAIL_PANE_MAX_FRACTION,
  REVIEW_DETAIL_PANE_MAX_WIDTH_PX,
  REVIEW_DETAIL_PANE_MIN_WIDTH_PX,
  REVIEW_DETAIL_PANE_STORAGE_PREFIX,
} from '@/constants/reviewDetailPane'

export interface ReviewPaneLayout {
  width: Ref<number>
  collapsed: Ref<boolean>
  maximized: Ref<boolean>
  persistenceError: Ref<string | null>
  setWidth: (px: number, containerWidth: number) => void
  toggleCollapsed: () => void
  toggleMaximized: () => void
}

interface StoredReviewPaneLayout {
  width: number
  collapsed: boolean
  maximized: boolean
}

function isStoredReviewPaneLayout(value: unknown): value is StoredReviewPaneLayout {
  return typeof value === 'object' && value !== null
    && 'width' in value && typeof value.width === 'number' && Number.isFinite(value.width)
    && value.width >= REVIEW_DETAIL_PANE_MIN_WIDTH_PX && value.width <= REVIEW_DETAIL_PANE_MAX_WIDTH_PX
    && 'collapsed' in value && typeof value.collapsed === 'boolean'
    && 'maximized' in value && typeof value.maximized === 'boolean'
}

function storageKey(viewerKey: string): string {
  return `${REVIEW_DETAIL_PANE_STORAGE_PREFIX}${viewerKey}`
}

function readStoredLayout(viewerKey: string): StoredReviewPaneLayout | null {
  return readStoredJson(storageKey(viewerKey), isStoredReviewPaneLayout)
}

function writeStoredLayout(viewerKey: string, layout: StoredReviewPaneLayout): boolean {
  return writeStoredJson(storageKey(viewerKey), layout)
}

function clampToContainer(px: number, containerWidth: number): number {
  const max = Math.max(REVIEW_DETAIL_PANE_MIN_WIDTH_PX, containerWidth * REVIEW_DETAIL_PANE_MAX_FRACTION)
  return Math.min(Math.max(px, REVIEW_DETAIL_PANE_MIN_WIDTH_PX), max)
}

export function useReviewPaneLayout(viewerKey: () => string): ReviewPaneLayout {
  const width = ref(REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX)
  const collapsed = ref(false)
  const maximized = ref(false)
  const persistenceError = ref<string | null>(null)

  watch(viewerKey, (key) => {
    const stored = readStoredLayout(key)
    width.value = stored?.width ?? REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX
    collapsed.value = stored?.collapsed ?? false
    maximized.value = stored?.maximized ?? false
  }, { immediate: true })

  function persist(): void {
    const key = viewerKey()
    const saved = writeStoredLayout(key, {
      width: width.value, collapsed: collapsed.value, maximized: maximized.value,
    })
    persistenceError.value = saved ? null : REVIEW_DETAIL_PANE_COPY.persistenceFailed
    if (!saved) useBackgroundTasksStore().recordFailure({ kind: 'component-progress',
      subject: REVIEW_DETAIL_PANE_COPY.persistenceFailed, identityKey: key },
      REVIEW_DETAIL_PANE_COPY.persistenceFailed, null, true)
  }

  function setWidth(px: number, containerWidth: number): void {
    width.value = clampToContainer(px, containerWidth)
    persist()
  }

  function toggleCollapsed(): void {
    collapsed.value = !collapsed.value
    if (collapsed.value) maximized.value = false
    persist()
  }

  function toggleMaximized(): void {
    maximized.value = !maximized.value
    if (maximized.value) collapsed.value = false
    persist()
  }

  return { width, collapsed, maximized, persistenceError, setWidth, toggleCollapsed, toggleMaximized }
}
