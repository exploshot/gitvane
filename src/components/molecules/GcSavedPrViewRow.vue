<script setup lang="ts">
import { computed, nextTick, ref, useId } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcExplorerOverlayRow from '@/components/molecules/GcExplorerOverlayRow.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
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

const matchLabel = computed<string | null>(() => {
  const preview = props.preview
  return preview === null || preview.truncated ? null : SAVED_PR_VIEW_COPY.matches(preview.matched)
})
const reorderHintId = `saved-pr-view-reorder-${useId()}`
const rowElement = ref<HTMLLIElement | null>(null)
const cancelButton = ref<InstanceType<typeof GcButton> | null>(null)

function requestRemoval(): void {
  emit('requestRemove')
  void nextTick(() => cancelButton.value?.focus())
}

function cancelRemoval(): void {
  emit('cancelRemove')
  void nextTick(() => rowElement.value?.querySelector<HTMLElement>('[data-saved-pr-view-id]')?.focus())
}
</script>

<template>
  <li
    ref="rowElement"
    role="presentation"
    :data-ui="`${namespace}.row`"
    :data-origin="entry.origin"
    :data-kind="entry.kind"
    class="min-w-0"
  >
    <GcExplorerOverlayRow :confirming="confirmingRemoval" :selected="selected" :data-ui="`${namespace}.row.frame`">
      <template #default>
        <GcListRow
          role="option"
          :data-saved-pr-view-id="entry.id"
          :data-ui="`${namespace}.row.select`"
          :selected="selected"
          :aria-setsize="setSize"
          :aria-posinset="position"
          :tabindex="active ? 0 : -1"
          density="compact"
          class="h-full flex-1 rounded-gc-4"
          @focus="emit('focus')"
          @click="emit('focus'); emit('select')"
        >
          <template #leading><GcIcon :name="entry.kind === 'rejected' ? 'warning' : 'pullRequests'" size="nav" :class="entry.kind === 'rejected' ? 'saved-view-warning' : ''" /></template>
          <template #title><span class="block truncate">{{ entry.name }}</span></template>
          <template v-if="matchLabel !== null" #meta><GcCountBadge :data-ui="`${namespace}.row.count`" :count="matchLabel" /></template>
        </GcListRow>
      </template>
      <template #confirm>
        <span :data-ui="`${namespace}.row.remove-confirm`" class="min-w-0 flex-1 truncate text-red">{{ SAVED_PR_VIEW_COPY.removeConfirm }}</span>
        <GcButton size="row" variant="ghost" type="button" :data-ui="`${namespace}.row.remove-confirm-yes`" :disabled="busy" @click="emit('confirmRemove')">{{ SAVED_PR_VIEW_COPY.removeConfirmYes }}</GcButton>
        <GcButton ref="cancelButton" size="row" variant="ghost" type="button" :data-ui="`${namespace}.row.remove-confirm-cancel`" @click="cancelRemoval">{{ SAVED_PR_VIEW_COPY.removeConfirmCancel }}</GcButton>
      </template>
      <template #actions>
        <span :id="reorderHintId" class="sr-only">{{ SAVED_PR_VIEW_COPY.reorderHint }}</span>
        <GcButton size="row" variant="ghost"
          type="button"
          :data-ui="`${namespace}.row.move-up`"
          :data-saved-pr-view-reorder-id="entry.id"
          :aria-label="SAVED_PR_VIEW_COPY.moveUp"
          :aria-describedby="reorderHintId"
          :title="SAVED_PR_VIEW_COPY.reorderHint"
          :disabled="!reorderable || !canMoveUp || busy"
          @click="emit('move', -1)"
        >
          <GcIcon name="chevron" size="branch" class="rotate-180" />
        </GcButton>
        <GcButton size="row" variant="ghost"
          type="button"
          :data-ui="`${namespace}.row.move-down`"
          :data-saved-pr-view-reorder-id="entry.id"
          :aria-label="SAVED_PR_VIEW_COPY.moveDown"
          :aria-describedby="reorderHintId"
          :title="SAVED_PR_VIEW_COPY.reorderHint"
          :disabled="!reorderable || !canMoveDown || busy"
          @click="emit('move', 1)"
        >
          <GcIcon name="chevron" size="branch" />
        </GcButton>
        <GcButton size="row" variant="ghost"
          type="button"
          :data-ui="`${namespace}.row.edit`"
          :disabled="busy"
          @click="emit('edit')"
        >{{ SAVED_PR_VIEW_COPY.edit }}</GcButton>
        <GcButton size="row" variant="ghost"
          type="button"
          :data-ui="`${namespace}.row.remove`"
          :disabled="busy"
          @click="requestRemoval"
        >{{ SAVED_PR_VIEW_COPY.remove }}</GcButton>
      </template>
    </GcExplorerOverlayRow>
  </li>
</template>

<style scoped>
.saved-view-warning { flex: none; color: var(--gc-tx2); }
</style>
