<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcGraphRefMenuRow from '@/components/molecules/GcGraphRefMenuRow.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { trapTab } from '@/composables/useFocusTrap'
import { graphRefMenuPlacement } from '@/composables/useGraphRefMenu'
import type { GraphRefAnchor, GraphRefEntry, GraphRefViewport } from '@/composables/useGraphRefMenu'
import { GRAPH_REF_MENU_ATTRIBUTE, GRAPH_REF_MENU_COPY, GRAPH_REF_MENU_ITEM_ATTRIBUTE, GRAPH_REF_MENU_KEYS, GRAPH_REF_MENU_GEOMETRY, GRAPH_REF_MENU_OVERSCAN_ROWS, GRAPH_REF_MENU_ROW_HEIGHT_PX } from '@/constants/graphRefMenu'
import { useMessagesStore } from '@/stores/messages'

const props = defineProps<{
  entries: readonly GraphRefEntry[]; anchor: GraphRefAnchor; viewport: GraphRefViewport
  pending: boolean; error: string | null; menuId: string
}>()
const emit = defineEmits<{ act: [entry: GraphRefEntry]; hoverEnter: []; hoverLeave: [] }>()
const messages = useMessagesStore()
watch(() => props.error, failure => {
  if (failure) messages.add({ key: `graph-ref:${failure}`, severity: 'error', source: GRAPH_REF_MENU_COPY.heading, text: failure })
}, { immediate: true })

const panelRef = ref<HTMLElement | null>(null)
const items = computed(() => props.entries)
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  items, GRAPH_REF_MENU_ROW_HEIGHT_PX, GRAPH_REF_MENU_OVERSCAN_ROWS,
)
const placement = computed(() => graphRefMenuPlacement(props.anchor, props.viewport, props.entries.length))

function mountedRows(): HTMLElement[] {
  return [...(containerRef.value?.querySelectorAll<HTMLElement>(`[${GRAPH_REF_MENU_ITEM_ATTRIBUTE}]`) ?? [])]
}

async function focusIndex(index: number): Promise<void> {
  const container = containerRef.value
  const bounded = Math.max(0, Math.min(props.entries.length - 1, index))
  if (container === null || props.entries.length === 0) {
    panelRef.value?.focus()
    return
  }
  const top = bounded * GRAPH_REF_MENU_ROW_HEIGHT_PX
  if (top < container.scrollTop) container.scrollTop = top
  else if (top + GRAPH_REF_MENU_ROW_HEIGHT_PX > container.scrollTop + container.clientHeight) {
    container.scrollTop = top + GRAPH_REF_MENU_ROW_HEIGHT_PX - container.clientHeight
  }
  container.dispatchEvent(new Event('scroll'))
  await nextTick()
  const target = props.entries[bounded]?.fullName
  mountedRows().find((row) => row.getAttribute(GRAPH_REF_MENU_ITEM_ATTRIBUTE) === target)?.focus()
}

function focusedIndex(): number {
  const active = document.activeElement
  const name = active instanceof Element
    ? active.closest(`[${GRAPH_REF_MENU_ITEM_ATTRIBUTE}]`)?.getAttribute(GRAPH_REF_MENU_ITEM_ATTRIBUTE) ?? null
    : null
  return props.entries.findIndex((entry) => entry.fullName === name)
}

function navigationTarget(key: string, current: number): number | null {
  if (key === GRAPH_REF_MENU_KEYS.down) return current + 1
  if (key === GRAPH_REF_MENU_KEYS.up) return current - 1
  if (key === GRAPH_REF_MENU_KEYS.first) return 0
  if (key === GRAPH_REF_MENU_KEYS.last) return props.entries.length - 1
  return null
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === GRAPH_REF_MENU_KEYS.tab) { trapTab(panelRef.value, event); return }
  const target = navigationTarget(event.key, focusedIndex())
  if (target === null) return
  event.preventDefault()
  event.stopPropagation()
  void focusIndex(target)
}

async function focusFirst(): Promise<void> {
  await nextTick()
  await focusIndex(0)
}

defineExpose({ focusFirst })
</script>

<template>
  <Teleport to="body">
    <section
      :id="menuId" ref="panelRef" :[GRAPH_REF_MENU_ATTRIBUTE]="menuId" role="dialog" tabindex="-1"
      :aria-label="GRAPH_REF_MENU_COPY.heading" :data-flipped="placement.flipped"
      class="fixed flex flex-col overflow-hidden rounded-gc-6 border border-bd bg-panel text-tx shadow-lg"
      :style="{ zIndex: GRAPH_REF_MENU_GEOMETRY.layer, left: `${placement.left}px`, top: `${placement.top}px`, width: `${placement.width}px`, maxHeight: `${placement.maxHeight}px` }"
      @keydown="onKeydown" @focusin="emit('hoverEnter')" @mouseenter="emit('hoverEnter')" @mouseleave="emit('hoverLeave')"
    >
      <p v-if="entries.length === 0" class="px-gc-8 py-gc-4 text-gc-11 text-tx2">{{ GRAPH_REF_MENU_COPY.empty }}</p>
      <div
        v-else ref="containerRef" data-graph-ref-list role="list" :aria-label="GRAPH_REF_MENU_COPY.heading"
        class="min-h-0 overflow-y-auto" @scroll="onScroll"
      >
        <div class="relative" :style="{ height: `${totalHeightPx}px` }">
          <GcGraphRefMenuRow
            v-for="(entry, index) in visibleItems" :key="entry.fullName" :entry="entry" :pending="pending"
            class="absolute inset-x-0" :style="{ top: `${(range.first + index) * GRAPH_REF_MENU_ROW_HEIGHT_PX}px` }"
            @act="emit('act', $event)"
          />
        </div>
      </div>
    </section>
  </Teleport>
</template>
