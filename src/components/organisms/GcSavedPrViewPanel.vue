<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { storeToRefs } from 'pinia'
import { nextTick, ref, watch } from 'vue'

import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcSavedPrViewRow from '@/components/molecules/GcSavedPrViewRow.vue'
import GcSavedPrViewEditor from '@/components/organisms/GcSavedPrViewEditor.vue'
import type { SavedPrViewEntry } from '@/composables/savedPrViewOrder'
import { useSavedPrViewPanel } from '@/composables/useSavedPrViewPanel'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import type { SavedPrViewInput } from '@/types/generated/bindings'

const NAMESPACE = 'saved-pr-views'

const props = defineProps<{ accountId: string | null }>()
const store = useSavedPrViewsStore()
const {
  providerAccountId, entries, loadState, loadError,
  selectedViewId, matchCounts, mutationPending,
  reorderable, nextSortOrder,
} = storeToRefs(store)
const { listRef, activeIndex, activate, onKeydown, reorder } = useSavedPrViewPanel(() => props.accountId)

const open = defineModel<boolean>('open', { default: true })
const panelRef = ref<HTMLElement | null>(null)
const editorOpen = ref(false)
const editorEntry = ref<SavedPrViewEntry | null>(null)
const editorSavedId = ref<string | null>(null)
const confirmingRemovalId = ref<string | null>(null)
const pendingRemovalIndex = ref<number | null>(null)

watch(providerAccountId, () => {
  closeEditor()
  confirmingRemovalId.value = null
  pendingRemovalIndex.value = null
}, { flush: 'sync' })

watch(entries, (next) => {
  const pending = confirmingRemovalId.value
  if (pending === null || next.some(entry => entry.id === pending)) return
  confirmingRemovalId.value = null
  const removedIndex = pendingRemovalIndex.value
  if (removedIndex === null) return
  pendingRemovalIndex.value = null
  const accountId = providerAccountId.value
  if (next.length === 0) {
    void nextTick(() => {
      if (providerAccountId.value !== accountId) return
      panelRef.value?.querySelector<HTMLElement>(`[data-ui="${NAMESPACE}.create"]`)?.focus()
    })
    return
  }
  const nextIndex = Math.min(removedIndex, next.length - 1)
  activate(nextIndex)
  void nextTick(() => {
    if (providerAccountId.value !== accountId) return
    listRef.value?.querySelectorAll<HTMLElement>('[data-saved-pr-view-id]')[nextIndex]?.focus()
  })
}, { flush: 'sync' })

function openCreate(): void {
  if (mutationPending.value) return
  editorEntry.value = null
  editorSavedId.value = null
  editorOpen.value = true
}

function openEdit(entry: SavedPrViewEntry): void {
  editorEntry.value = entry
  editorSavedId.value = null
  editorOpen.value = true
}

function closeEditor(): void {
  editorOpen.value = false
  editorEntry.value = null
  editorSavedId.value = null
}

async function submitEditor(input: SavedPrViewInput): Promise<void> {
  const accountId = providerAccountId.value
  const saved = await store.save(input, id => {
    if (providerAccountId.value === accountId && editorOpen.value) editorSavedId.value = id
  })
  if (saved) closeEditor()
}

async function confirmRemoval(id: string): Promise<void> {
  const accountId = providerAccountId.value
  const removedIndex = entries.value.findIndex(entry => entry.id === id)
  if (removedIndex < 0) return
  pendingRemovalIndex.value = removedIndex
  const removed = await store.remove(id)
  if (providerAccountId.value !== accountId) return
  if (!removed) {
    pendingRemovalIndex.value = null
    await nextTick()
    const focusTarget = loadError.value === null ? `${NAMESPACE}.row.remove-confirm-yes` : `${NAMESPACE}.create`
    panelRef.value?.querySelector<HTMLElement>(`[data-ui="${focusTarget}"]`)?.focus()
    return
  }
  if (pendingRemovalIndex.value === null) return
  pendingRemovalIndex.value = null
  confirmingRemovalId.value = null
  if (entries.value.length === 0) {
    await nextTick()
    panelRef.value?.querySelector<HTMLElement>(`[data-ui="${NAMESPACE}.create"]`)?.focus()
    return
  }
  const nextIndex = Math.min(removedIndex, entries.value.length - 1)
  activate(nextIndex)
  await nextTick()
  listRef.value?.querySelectorAll<HTMLElement>('[data-saved-pr-view-id]')[nextIndex]?.focus()
}
</script>

<template>
  <section ref="panelRef" :data-ui="NAMESPACE" class="saved-view-panel">
    <GcSectionHeader variant="eyebrow" collapsible data-ui="explorer-section"
      :title="SAVED_PR_VIEW_COPY.heading"
      :count="loadState === 'ready' ? entries.length : null"
      :expanded="open"
      :toggle-ui="`${NAMESPACE}.toggle`"
      class="saved-view-panel-header"
      @toggle="open = !open"
    >
      <template #actions>
        <GcIconButton
          :label="SAVED_PR_VIEW_COPY.create"
          icon="plus"
          :data-ui="`${NAMESPACE}.create`"
          :disabled="providerAccountId === null || (mutationPending && entries.length > 0)"
          :aria-disabled="mutationPending || undefined"
          @click="openCreate"
        />
      </template>
    </GcSectionHeader>

    <div v-show="open" :aria-busy="loadState === 'loading'" :data-ui="`${NAMESPACE}.body`">
      <GcEmptyState v-if="providerAccountId === null" :data-ui="`${NAMESPACE}.no-account`" icon="pullRequests" :line="SAVED_PR_VIEW_COPY.noAccount" />
      <template v-else-if="loadError !== null"></template>
      <GcEmptyState v-else-if="loadState !== 'loading' && entries.length === 0" :data-ui="`${NAMESPACE}.empty`" icon="pullRequests" :line="SAVED_PR_VIEW_COPY.empty" />
      <template v-else-if="entries.length > 0">
        <ul
          ref="listRef"
          role="listbox"
          :aria-label="SAVED_PR_VIEW_COPY.listLabel"
          :data-ui="`${NAMESPACE}.list`"
          class="saved-view-panel-list"
          @keydown="onKeydown"
        >
          <GcSavedPrViewRow
            v-for="(entry, index) in entries"
            :key="entry.id"
            :entry="entry"
            :namespace="NAMESPACE"
            :selected="entry.id === selectedViewId"
            :active="index === activeIndex"
            :position="index + 1"
            :set-size="entries.length"
            :preview="matchCounts[entry.id] ?? null"
            :reorderable="reorderable"
            :can-move-up="index > 0"
            :can-move-down="index < entries.length - 1"
            :busy="mutationPending"
            :confirming-removal="confirmingRemovalId === entry.id"
            @focus="activate(index)"
            @select="store.select(entry.id)"
            @edit="openEdit(entry)"
            @request-remove="confirmingRemovalId = entry.id"
            @cancel-remove="confirmingRemovalId = null"
            @confirm-remove="confirmRemoval(entry.id)"
            @move="reorder(entry.id, $event)"
          />
        </ul>
      </template>
    </div>

    <GcSavedPrViewEditor
      :open="editorOpen"
      :entry="editorEntry"
      :saved-id="editorSavedId"
      :namespace="`${NAMESPACE}.editor`"
      :next-sort-order="nextSortOrder"
      :pending="mutationPending"
      @close="closeEditor"
      @submit="submitEditor"
    />
  </section>
</template>

<style scoped>
.saved-view-panel-header { position: sticky; top: 0; z-index: 1; height: var(--gc-size-28); }
.saved-view-panel-list { display: flex; flex-direction: column; }
.saved-view-panel-list:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
</style>
