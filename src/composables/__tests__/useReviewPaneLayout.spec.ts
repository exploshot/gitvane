import { effectScope, nextTick, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import {
  REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX,
  REVIEW_DETAIL_PANE_COPY,
  REVIEW_DETAIL_PANE_MAX_WIDTH_PX,
  REVIEW_DETAIL_PANE_MIN_WIDTH_PX,
  REVIEW_DETAIL_PANE_STORAGE_PREFIX,
} from '@/constants/reviewDetailPane'
import { useReviewPaneLayout } from '@/composables/useReviewPaneLayout'

let storage: Map<string, string>
const scopes: ReturnType<typeof effectScope>[] = []

function setup(viewerKey: () => string) {
  const scope = effectScope()
  scopes.push(scope)
  const layout = scope.run(() => useReviewPaneLayout(viewerKey))
  if (layout === undefined) throw new Error('effectScope.run returned undefined')
  return layout
}

beforeEach(() => {
  setActivePinia(createPinia())
  storage = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: vi.fn((key: string) => storage.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => { storage.set(key, value) }),
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
  for (const scope of scopes.splice(0)) scope.stop()
})

describe('useReviewPaneLayout', () => {
  it('falls back to the default width when localStorage throws', () => {
    vi.stubGlobal('localStorage', {
      getItem: vi.fn(() => { throw new Error('blocked') }),
      setItem: vi.fn(() => { throw new Error('blocked') }),
    })
    const layout = setup(() => 'tab-1')
    expect(layout.width.value).toBe(REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX)
    expect(layout.collapsed.value).toBe(false)
    expect(layout.maximized.value).toBe(false)
    expect(() => layout.setWidth(700, 2000)).not.toThrow()
    expect(layout.width.value).toBe(700)
  })

  it('rejects a stored width outside the clamp', () => {
    storage.set(`${REVIEW_DETAIL_PANE_STORAGE_PREFIX}tab-1`, JSON.stringify({
      width: REVIEW_DETAIL_PANE_MIN_WIDTH_PX - 1, collapsed: false, maximized: false,
    }))
    const tooNarrow = setup(() => 'tab-1')
    expect(tooNarrow.width.value).toBe(REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX)

    storage.set(`${REVIEW_DETAIL_PANE_STORAGE_PREFIX}tab-2`, JSON.stringify({
      width: REVIEW_DETAIL_PANE_MAX_WIDTH_PX + 1, collapsed: false, maximized: false,
    }))
    const tooWide = setup(() => 'tab-2')
    expect(tooWide.width.value).toBe(REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX)
  })

  it('keeps separate widths per viewer key', async () => {
    const key = ref('tab-a')
    const layout = setup(() => key.value)
    layout.setWidth(600, 2000)
    expect(layout.width.value).toBe(600)

    key.value = 'tab-b'
    await nextTick()
    expect(layout.width.value).toBe(REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX)
    layout.setWidth(420, 2000)

    key.value = 'tab-a'
    await nextTick()
    expect(layout.width.value).toBe(600)

    key.value = 'tab-b'
    await nextTick()
    expect(layout.width.value).toBe(420)
  })

  it('reports failed persistence and clears the error after a successful write', () => {
    const setItem = vi.fn<(key: string, value: string) => void>((_key, _value) => { throw new Error('blocked') })
    vi.stubGlobal('localStorage', { getItem: vi.fn(() => null), setItem })
    const layout = setup(() => 'tab-1')

    layout.setWidth(700, 2000)

    expect(layout.width.value).toBe(700)
    expect(layout.persistenceError.value).toBe(REVIEW_DETAIL_PANE_COPY.persistenceFailed)
    expect(setItem).toHaveBeenCalledTimes(1)

    setItem.mockImplementation((key: string, value: string) => { storage.set(key, value) })
    layout.toggleCollapsed()

    expect(layout.persistenceError.value).toBeNull()
  })
})
