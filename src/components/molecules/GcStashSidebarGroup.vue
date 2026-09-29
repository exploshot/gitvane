<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcExplorerAsyncGroup from '@/components/molecules/GcExplorerAsyncGroup.vue'
import GcSaveStashForm from '@/components/molecules/GcSaveStashForm.vue'
import { relativeShort } from '@/composables/useRelativeTime'
import { STASH_COPY } from '@/constants/stash'
import type { StashLoadState } from '@/stores/stash'
import type { IpcError, StashEntry } from '@/types/generated/bindings'

const props = defineProps<{
  stashes: StashEntry[]
  stashState: StashLoadState
  stashError: IpcError | null
  isActionPending: (index: number) => boolean
  actionError: IpcError | null
  isSavePending: boolean
  now: number
}>()
const emit = defineEmits<{
  save: [message: string, includeUntracked: boolean]
  apply: [index: number, oid: string]
  pop: [index: number, oid: string]
  drop: [index: number, oid: string]
  select: [oid: string, parentOid: string, untrackedParentOid: string | null]
}>()

const NAMESPACE = 'explorer-stashes'
const open = ref(false)
const modalOpen = ref(false)
const saveForm = ref<InstanceType<typeof GcSaveStashForm> | null>(null)
const confirmingDrop = ref<Pick<StashEntry, 'index' | 'oid'> | null>(null)
const count = computed(() => props.stashes.length)

function toggleOpen(): void { open.value = !open.value }
function openModal(): void { modalOpen.value = true }
function closeModal(): void { modalOpen.value = false; saveForm.value?.reset() }
function submitSave(message: string, includeUntracked: boolean): void {
  emit('save', message, includeUntracked)
  closeModal()
}
watch(() => props.stashes.map(entry => [entry.index, entry.oid] as const), () => {
  const pending = confirmingDrop.value
  if (pending !== null && !props.stashes.some(entry => entry.index === pending.index && entry.oid === pending.oid)) cancelDrop()
}, { flush: 'sync' })
function isConfirmingDrop(entry: StashEntry): boolean {
  return confirmingDrop.value?.index === entry.index && confirmingDrop.value.oid === entry.oid
}
function requestDrop(entry: StashEntry): void {
  if (props.stashState !== 'ready') return
  confirmingDrop.value = { index: entry.index, oid: entry.oid }
}
function cancelDrop(): void {
  confirmingDrop.value = null
}
function confirmDrop(entry: StashEntry): void {
  if (props.stashState !== 'ready') return
  if (!isConfirmingDrop(entry) || !props.stashes.some(current => current.index === entry.index && current.oid === entry.oid)) return
  confirmingDrop.value = null
  emit('drop', entry.index, entry.oid)
}
function selectStash(entry: StashEntry): void {
  if (props.stashState !== 'ready') return
  emit('select', entry.oid, entry.parentOid, entry.untrackedParentOid)
}
function applyStash(entry: StashEntry): void {
  if (props.stashState !== 'ready') return
  emit('apply', entry.index, entry.oid)
}
function popStash(entry: StashEntry): void {
  if (props.stashState !== 'ready') return
  emit('pop', entry.index, entry.oid)
}
watch(() => props.stashState, state => {
  if (state !== 'ready') cancelDrop()
}, { flush: 'sync' })
function branchLabel(entry: StashEntry): string {
  return entry.branchName ?? STASH_COPY.noBranch
}
function createdAtLabel(entry: StashEntry): string | null {
  return entry.createdAt === null ? null : relativeShort(entry.createdAt, props.now)
}
</script>

<template>
  <section :data-ui="NAMESPACE" class="stash-group">
    <div class="stash-group-header">
      <button type="button" :aria-expanded="open" :data-ui="`${NAMESPACE}.toggle`" class="stash-group-toggle" @click="toggleOpen">
        <GcSectionLabel :label="STASH_COPY.heading" />
        <span class="stash-group-count">{{ stashState === 'ready' ? count : STASH_COPY.countUnknown }}</span>
        <GcIcon name="chevron" size="branch" :class="open ? '' : '-rotate-90'" class="stash-group-chevron" />
      </button>
      <GcButton size="row" :data-ui="`${NAMESPACE}.save`" :aria-label="STASH_COPY.stashChanges" @click="openModal">{{ STASH_COPY.stashChanges }}</GcButton>
    </div>
    <GcExplorerAsyncGroup v-show="open" :namespace="NAMESPACE" :state="stashState" :error="stashError"
      :count="count" :loading-text="STASH_COPY.loading" :empty-text="STASH_COPY.empty">
      <div v-for="entry in stashes" :key="`${entry.index}:${entry.oid}`" :data-ui="`${NAMESPACE}.row`" class="stash-group-row">
        <button type="button" :data-ui="`${NAMESPACE}.row.select`" class="stash-group-row-select" @click="selectStash(entry)">
          <span :data-ui="`${NAMESPACE}.row.message`" class="stash-group-row-message">{{ entry.message.length === 0 ? STASH_COPY.noMessage : entry.message }}</span>
          <span class="stash-group-row-detail">{{ branchLabel(entry) }}<template v-if="createdAtLabel(entry) !== null"> · {{ createdAtLabel(entry) }}</template></span>
        </button>
        <div v-if="isConfirmingDrop(entry)" :data-ui="`${NAMESPACE}.row.drop-confirm`" class="stash-group-row-confirm">
          <span>{{ STASH_COPY.dropConfirm }}</span>
          <GcButton :data-ui="`${NAMESPACE}.row.drop-confirm-yes`" :disabled="isActionPending(entry.index)" @click="confirmDrop(entry)">{{ STASH_COPY.dropConfirmYes }}</GcButton>
          <GcButton :data-ui="`${NAMESPACE}.row.drop-confirm-cancel`" @click="cancelDrop">{{ STASH_COPY.dropConfirmCancel }}</GcButton>
        </div>
        <div v-else class="stash-group-row-actions">
          <GcButton :data-ui="`${NAMESPACE}.row.apply`" :disabled="isActionPending(entry.index)" @click="applyStash(entry)">{{ STASH_COPY.apply }}</GcButton>
          <GcButton :data-ui="`${NAMESPACE}.row.pop`" :disabled="isActionPending(entry.index)" @click="popStash(entry)">{{ STASH_COPY.pop }}</GcButton>
          <GcButton :data-ui="`${NAMESPACE}.row.drop`" :disabled="isActionPending(entry.index)" @click="requestDrop(entry)">{{ STASH_COPY.drop }}</GcButton>
        </div>
      </div>
      <p v-if="actionError" role="alert" :data-ui="`${NAMESPACE}.action-error`" class="stash-group-note text-red">{{ actionError.message }}</p>
    </GcExplorerAsyncGroup>
    <GcModal :open="modalOpen" :title="STASH_COPY.stashChanges" role="dialog" @close="closeModal">
      <GcSaveStashForm ref="saveForm" :namespace="`${NAMESPACE}.save-form`" :pending="isSavePending" @submit="submitSave" />
    </GcModal>
  </section>
</template>

<style scoped>
.stash-group { border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.stash-group-header { display: flex; align-items: center; gap: var(--gc-size-6); padding: 0 var(--gc-size-6); }
.stash-group-toggle { display: flex; align-items: center; gap: var(--gc-size-6); flex: 1; min-width: 0; padding: var(--gc-size-6) var(--gc-size-6); text-align: left; }
.stash-group-count { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.stash-group-chevron { margin-left: auto; color: var(--gc-tx2); }
.stash-group-note { padding: var(--gc-size-4) var(--gc-size-12); font-size: var(--gc-size-11); color: var(--gc-tx2); }
.stash-group-row { display: flex; flex-direction: column; gap: var(--gc-size-4); padding: var(--gc-size-4) var(--gc-size-12); }
.stash-group-row-select { display: flex; flex-direction: column; gap: var(--gc-size-2); text-align: left; }
.stash-group-row-message { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-11); }
.stash-group-row-detail { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.stash-group-row-actions { display: flex; align-items: center; gap: var(--gc-size-6); }
.stash-group-row-confirm { display: flex; align-items: center; gap: var(--gc-size-6); font-size: var(--gc-size-11); }
</style>
