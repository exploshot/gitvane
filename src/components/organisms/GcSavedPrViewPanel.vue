<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcSavedPrViewRow from '@/components/molecules/GcSavedPrViewRow.vue'
import GcSavedPrViewEditor from '@/components/organisms/GcSavedPrViewEditor.vue'
import type { SavedPrViewEntry, SavedPrViewEvaluableEntry } from '@/composables/savedPrViewOrder'
import { useSavedPrViewPanel } from '@/composables/useSavedPrViewPanel'
import { SAVED_PR_VIEW_COPY, SAVED_PR_VIEW_COUNT_BUDGET } from '@/constants/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import type { SavedPrViewInput } from '@/types/generated/bindings'

const NAMESPACE = 'saved-pr-views'

const store = useSavedPrViewsStore()
const {
  providerAccountId, entries, limit, truncated, loadState, loadError, countError,
  selectedViewId, matchCounts, mutationPending, mutationError,
  reorderable, countsTruncated, nextSortOrder, selectedApplication,
} = storeToRefs(store)
const { listRef, activeIndex, activate, onKeydown, reorder } = useSavedPrViewPanel()

const open = ref(true)
const editorOpen = ref(false)
const editorEntry = ref<SavedPrViewEvaluableEntry | null>(null)
const editorSavedId = ref<string | null>(null)
const confirmingRemovalId = ref<string | null>(null)

watch(providerAccountId, () => {
  closeEditor()
  confirmingRemovalId.value = null
}, { flush: 'sync' })

watch(entries, (next) => {
  const pending = confirmingRemovalId.value
  if (pending !== null && !next.some(entry => entry.id === pending)) confirmingRemovalId.value = null
}, { flush: 'sync' })

function toggleOpen(): void {
  open.value = !open.value
}

function openCreate(): void {
  editorEntry.value = null
  editorSavedId.value = null
  editorOpen.value = true
}

function openEdit(entry: SavedPrViewEntry): void {
  if (entry.kind !== 'evaluable') return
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
  confirmingRemovalId.value = null
  await store.remove(id)
}
</script>

<template>
  <section :data-ui="NAMESPACE" class="saved-view-panel">
    <div class="saved-view-panel-header">
      <button type="button" :aria-expanded="open" :data-ui="`${NAMESPACE}.toggle`" class="saved-view-panel-toggle" @click="toggleOpen">
        <GcSectionLabel :label="SAVED_PR_VIEW_COPY.heading" />
        <span class="saved-view-panel-count">{{ loadState === 'ready' ? entries.length : SAVED_PR_VIEW_COPY.countUnknown }}</span>
        <GcIcon name="chevron" size="branch" :class="open ? '' : '-rotate-90'" class="saved-view-panel-chevron" />
      </button>
      <GcButton
        size="row"
        :data-ui="`${NAMESPACE}.create`"
        :disabled="providerAccountId === null || mutationPending"
        @click="openCreate"
      >{{ SAVED_PR_VIEW_COPY.create }}</GcButton>
    </div>

    <div v-show="open" :data-ui="`${NAMESPACE}.body`">
      <p v-if="providerAccountId === null" :data-ui="`${NAMESPACE}.no-account`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.noAccount }}</p>
      <p v-else-if="loadState === 'loading'" role="status" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.loading }}</p>
      <p v-else-if="loadError !== null" role="alert" :data-ui="`${NAMESPACE}.error`" class="saved-view-panel-note">{{ loadError }}</p>
      <p v-else-if="entries.length === 0" :data-ui="`${NAMESPACE}.empty`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.empty }}</p>
      <template v-else>
        <p v-if="countError !== null" role="alert" :data-ui="`${NAMESPACE}.count-error`" class="saved-view-panel-note">{{ countError }}</p>
        <p v-if="truncated" role="status" :data-ui="`${NAMESPACE}.truncated`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.truncated(limit) }}</p>
        <p v-if="countsTruncated" role="status" :data-ui="`${NAMESPACE}.counts-truncated`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.countsTruncated(SAVED_PR_VIEW_COUNT_BUDGET) }}</p>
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
        <p :data-ui="`${NAMESPACE}.reorder-hint`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.reorderHint }}</p>
        <p v-if="selectedApplication === 'partial'" role="status" :data-ui="`${NAMESPACE}.partially-applied`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.partiallyApplied }}</p>
        <p v-else-if="selectedViewId !== null && selectedApplication === 'none'" role="status" :data-ui="`${NAMESPACE}.not-applied`" class="saved-view-panel-note">{{ SAVED_PR_VIEW_COPY.notApplied }}</p>
      </template>
      <p v-if="mutationError !== null" role="alert" :data-ui="`${NAMESPACE}.mutation-error`" class="saved-view-panel-note">{{ mutationError }}</p>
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
.saved-view-panel { border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.saved-view-panel-header { display: flex; align-items: center; gap: var(--gc-size-6); padding: 0 var(--gc-size-6); }
.saved-view-panel-toggle { display: flex; align-items: center; gap: var(--gc-size-6); flex: 1; min-width: 0; padding: var(--gc-size-6); text-align: left; }
.saved-view-panel-toggle:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
.saved-view-panel-count { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-panel-chevron { margin-left: auto; color: var(--gc-tx2); }
.saved-view-panel-note { padding: var(--gc-size-4) var(--gc-size-12); font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-panel-list { display: flex; flex-direction: column; }
.saved-view-panel-list:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
</style>
