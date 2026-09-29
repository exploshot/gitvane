<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref, watch } from 'vue'

import GcExplorerIconButton from '@/components/atoms/GcExplorerIconButton.vue'
import GcExplorerSectionHeader from '@/components/molecules/GcExplorerSectionHeader.vue'
import GcSavedPrViewRow from '@/components/molecules/GcSavedPrViewRow.vue'
import GcSavedPrViewEditor from '@/components/organisms/GcSavedPrViewEditor.vue'
import type { SavedPrViewEntry, SavedPrViewEvaluableEntry } from '@/composables/savedPrViewOrder'
import { useSavedPrViewPanel } from '@/composables/useSavedPrViewPanel'
import { SAVED_PR_VIEW_COPY, SAVED_PR_VIEW_COUNT_BUDGET } from '@/constants/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import type { SavedPrViewInput } from '@/types/generated/bindings'

const NAMESPACE = 'saved-pr-views'

const props = withDefaults(defineProps<{ accountId: string | null; accountFailure?: string | null }>(), { accountFailure: null })
const store = useSavedPrViewsStore()
const {
  providerAccountId, entries, limit, truncated, loadState, loadError, countError,
  selectedViewId, matchCounts, mutationPending, mutationError,
  reorderable, countsTruncated, nextSortOrder, selectedApplication,
} = storeToRefs(store)
const { listRef, activeIndex, activate, onKeydown, reorder } = useSavedPrViewPanel(() => props.accountId)

const open = defineModel<boolean>('open', { default: true })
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
    <GcExplorerSectionHeader
      :label="SAVED_PR_VIEW_COPY.heading"
      :count="loadState === 'ready' ? entries.length : null"
      :expanded="open"
      :toggle-ui="`${NAMESPACE}.toggle`"
      class="saved-view-panel-header"
      @toggle="open = !open"
    >
      <template #actions>
        <GcExplorerIconButton
          :label="SAVED_PR_VIEW_COPY.create"
          icon="plus"
          :data-ui="`${NAMESPACE}.create`"
          :disabled="providerAccountId === null || mutationPending"
          @click="openCreate"
        />
      </template>
    </GcExplorerSectionHeader>

    <div v-show="open" :data-ui="`${NAMESPACE}.body`">
      <p v-if="providerAccountId === null" :data-ui="`${NAMESPACE}.no-account`" :role="accountFailure === null ? undefined : 'status'" class="saved-view-panel-note">
        {{ accountFailure === null ? SAVED_PR_VIEW_COPY.noAccount : SAVED_PR_VIEW_COPY.accountUnresolved(accountFailure) }}
      </p>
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
.saved-view-panel-header { position: sticky; top: 0; z-index: 1; height: var(--gc-size-28); }
.saved-view-panel-note { padding: var(--gc-size-4) var(--gc-size-12); font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-panel-list { display: flex; flex-direction: column; }
.saved-view-panel-list:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
</style>
