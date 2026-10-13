import { storeToRefs } from 'pinia'
import { nextTick, ref, watch } from 'vue'
import type { Ref } from 'vue'

import type { SavedPrViewEntry } from '@/composables/savedPrViewOrder'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'

const SELECTOR_ATTRIBUTE = 'data-saved-pr-view-id'
const REORDER_BUTTON_ATTRIBUTE = 'data-saved-pr-view-reorder-id'

export interface SavedPrViewPanel {
  listRef: Ref<HTMLElement | null>
  entries: Ref<SavedPrViewEntry[]>
  activeIndex: Ref<number>
  activate: (index: number) => void
  onKeydown: (event: KeyboardEvent) => void
  reorder: (id: string, offset: number) => Promise<void>
}

export function useSavedPrViewPanel(providerAccountId: () => string | null): SavedPrViewPanel {
  const store = useSavedPrViewsStore()
  const { entries } = storeToRefs(store)
  const listRef = ref<HTMLElement | null>(null)
  const activeIndex = ref(0)

  watch(providerAccountId, (accountId) => {
    store.setAccount(accountId)
  }, { immediate: true })

  watch(entries, (next) => {
    if (activeIndex.value > next.length - 1) activeIndex.value = Math.max(0, next.length - 1)
  })

  async function focusActive(): Promise<void> {
    await nextTick()
    const entry = entries.value[activeIndex.value]
    const list = listRef.value
    if (entry === undefined || list === null) return
    list.querySelector<HTMLElement>(`[${SELECTOR_ATTRIBUTE}="${CSS.escape(entry.id)}"]`)?.focus()
  }

  function activate(index: number): void {
    const count = entries.value.length
    if (count === 0) return
    activeIndex.value = Math.max(0, Math.min(count - 1, index))
  }

  function step(offset: number): void {
    activate(activeIndex.value + offset)
    void focusActive()
  }

  async function reorder(id: string, offset: number): Promise<void> {
    const moved = await store.reorder(id, offset)
    if (!moved) return
    const index = entries.value.findIndex(entry => entry.id === id)
    if (index >= 0) activeIndex.value = index
    await focusActive()
  }

  function onKeydown(event: KeyboardEvent): void {
    const button = event.target instanceof HTMLButtonElement ? event.target : null
    const isViewButton = button?.hasAttribute(SELECTOR_ATTRIBUTE) ?? false
    const buttonViewId = button?.getAttribute(REORDER_BUTTON_ATTRIBUTE) ?? null
    const arrow = event.key === 'ArrowDown' || event.key === 'ArrowUp'
    if (button !== null && !isViewButton && (buttonViewId === null || !event.altKey || !arrow)) return
    const entry = entries.value[activeIndex.value]
    if (arrow) {
      const offset = event.key === 'ArrowDown' ? 1 : -1
      event.preventDefault()
      if (!event.altKey) step(offset)
      else if (buttonViewId !== null) void reorder(buttonViewId, offset)
      else if (entry !== undefined) void reorder(entry.id, offset)
      return
    }
    if (event.key === 'Home') {
      event.preventDefault()
      activate(0)
      void focusActive()
      return
    }
    if (event.key === 'End') {
      event.preventDefault()
      activate(entries.value.length - 1)
      void focusActive()
      return
    }
    if ((event.key === 'Enter' || event.key === ' ') && entry !== undefined) {
      event.preventDefault()
      store.select(entry.id)
    }
  }

  return { listRef, entries, activeIndex, activate, onKeydown, reorder }
}
