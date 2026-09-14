<script setup lang="ts">
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { savedPrViewPredicateLabel } from '@/composables/savedPrViewFilter'
import type { SavedPrViewEntry } from '@/composables/savedPrViewOrder'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import type { SavedPrViewMatchPreview } from '@/types/generated/bindings'

const props = defineProps<{
  entry: SavedPrViewEntry
  namespace: string
  selected: boolean
  active: boolean
  position: number
  setSize: number
  preview: SavedPrViewMatchPreview | null
  reorderable: boolean
  canMoveUp: boolean
  canMoveDown: boolean
  busy: boolean
  confirmingRemoval: boolean
}>()

const emit = defineEmits<{
  select: []
  focus: []
  edit: []
  requestRemove: []
  confirmRemove: []
  cancelRemove: []
  move: [offset: number]
}>()

const rejectionDetail = computed<string | null>(() => {
  if (props.entry.kind !== 'rejected') return null
  const reason = props.entry.rejection.reason
  if (reason.kind === 'undecodable') return SAVED_PR_VIEW_COPY.undecodable
  const predicate = savedPrViewPredicateLabel(reason) ?? SAVED_PR_VIEW_COPY.unknownPredicate
  return SAVED_PR_VIEW_COPY.unsupported(predicate)
})

const matchLabel = computed<string | null>(() => {
  const preview = props.preview
  if (preview === null) return null
  return preview.truncated
    ? SAVED_PR_VIEW_COPY.matchesTruncated(preview.limit)
    : SAVED_PR_VIEW_COPY.matches(preview.matched)
})
</script>

<template>
  <li
    role="presentation"
    :data-ui="`${namespace}.row`"
    :data-origin="entry.origin"
    :data-kind="entry.kind"
    class="saved-view-row"
  >
    <button
      type="button"
      role="option"
      :data-saved-pr-view-id="entry.id"
      :data-ui="`${namespace}.row.select`"
      :aria-selected="selected"
      :aria-setsize="setSize"
      :aria-posinset="position"
      :aria-describedby="rejectionDetail === null ? undefined : `${namespace}-reason-${entry.id}`"
      :tabindex="active ? 0 : -1"
      class="saved-view-select"
      :class="selected ? 'saved-view-select-active' : ''"
      @focus="emit('focus')"
      @click="emit('focus'); emit('select')"
    >
      <GcIcon v-if="entry.kind === 'rejected'" name="warning" size="branch" class="saved-view-warning" />
      <span class="saved-view-name">{{ entry.name }}</span>
      <span v-if="matchLabel !== null" :data-ui="`${namespace}.row.count`" class="saved-view-count">{{ matchLabel }}</span>
      <span
        v-else-if="entry.kind === 'rejected'"
        :data-ui="`${namespace}.row.not-evaluable`"
        class="saved-view-count"
      >{{ SAVED_PR_VIEW_COPY.notEvaluable }}</span>
    </button>
    <p
      v-if="rejectionDetail !== null"
      :id="`${namespace}-reason-${entry.id}`"
      :data-ui="`${namespace}.row.reason`"
      class="saved-view-reason"
    >{{ rejectionDetail }}</p>
    <div v-if="confirmingRemoval" :data-ui="`${namespace}.row.remove-confirm`" class="saved-view-actions">
      <span class="saved-view-confirm-text">{{ SAVED_PR_VIEW_COPY.removeConfirm }}</span>
      <button type="button" :data-ui="`${namespace}.row.remove-confirm-yes`" :disabled="busy" class="saved-view-action" @click="emit('confirmRemove')">{{ SAVED_PR_VIEW_COPY.removeConfirmYes }}</button>
      <button type="button" :data-ui="`${namespace}.row.remove-confirm-cancel`" class="saved-view-action" @click="emit('cancelRemove')">{{ SAVED_PR_VIEW_COPY.removeConfirmCancel }}</button>
    </div>
    <div v-else class="saved-view-actions">
      <button
        type="button"
        :data-ui="`${namespace}.row.move-up`"
        :aria-label="SAVED_PR_VIEW_COPY.moveUp"
        :disabled="!reorderable || !canMoveUp || busy"
        class="saved-view-action"
        @click="emit('move', -1)"
      >
        <GcIcon name="chevron" size="branch" class="rotate-180" />
      </button>
      <button
        type="button"
        :data-ui="`${namespace}.row.move-down`"
        :aria-label="SAVED_PR_VIEW_COPY.moveDown"
        :disabled="!reorderable || !canMoveDown || busy"
        class="saved-view-action"
        @click="emit('move', 1)"
      >
        <GcIcon name="chevron" size="branch" />
      </button>
      <button
        v-if="entry.kind === 'evaluable'"
        type="button"
        :data-ui="`${namespace}.row.edit`"
        :disabled="busy"
        class="saved-view-action"
        @click="emit('edit')"
      >{{ SAVED_PR_VIEW_COPY.edit }}</button>
      <button
        type="button"
        :data-ui="`${namespace}.row.remove`"
        :disabled="busy"
        class="saved-view-action"
        @click="emit('requestRemove')"
      >{{ SAVED_PR_VIEW_COPY.remove }}</button>
    </div>
  </li>
</template>

<style scoped>
.saved-view-row { display: flex; flex-direction: column; gap: var(--gc-size-2); padding: var(--gc-size-4) var(--gc-size-12); }
.saved-view-select { display: flex; align-items: center; gap: var(--gc-size-6); width: 100%; min-width: 0; text-align: left; font-size: var(--gc-size-11); }
.saved-view-select:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
.saved-view-select-active { color: var(--gc-tx); background: var(--gc-acbg); }
.saved-view-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1; min-width: 0; }
.saved-view-count { flex: none; font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-warning { flex: none; color: var(--gc-tx2); }
.saved-view-reason { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-actions { display: flex; align-items: center; gap: var(--gc-size-6); }
.saved-view-action { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.saved-view-action:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
.saved-view-action:disabled { cursor: not-allowed; opacity: 0.5; }
.saved-view-confirm-text { font-size: var(--gc-size-10); }
</style>
