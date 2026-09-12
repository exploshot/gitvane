<script setup lang="ts">
import { computed, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcAddSubtreeForm from '@/components/molecules/GcAddSubtreeForm.vue'
import { validateSubtreeRemoteUrl } from '@/composables/useSubmodules'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import type { IpcError, SubtreeEntry } from '@/types/generated/bindings'

const props = defineProps<{
  subtrees: SubtreeEntry[]
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  isPullPending: (prefix: string) => boolean
  actionError: IpcError | null
  isAddPending: boolean
}>()
const emit = defineEmits<{
  pull: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  add: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
}>()

const NAMESPACE = 'explorer-subtrees'
const open = ref(false)
const modalOpen = ref(false)
const addForm = ref<InstanceType<typeof GcAddSubtreeForm> | null>(null)
const count = computed(() => props.subtrees.length)

function toggleOpen(): void { open.value = !open.value }
function openModal(): void { modalOpen.value = true }
function closeModal(): void { modalOpen.value = false; addForm.value?.reset() }
function submitAdd(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  emit('add', prefix, remoteUrl, gitRef, squash)
  closeModal()
}
function pullableRemoteUrl(entry: SubtreeEntry): string | null {
  return entry.remoteHint !== null && validateSubtreeRemoteUrl(entry.remoteHint) === null ? entry.remoteHint : null
}
function pull(entry: SubtreeEntry): void {
  const remoteUrl = pullableRemoteUrl(entry)
  if (remoteUrl === null) return
  emit('pull', entry.prefix, remoteUrl, SUBTREE_DEFAULT_REF, false)
}
function hoverDetail(entry: SubtreeEntry): string {
  return `${SUBMODULE_COPY.subtreeSplit}: ${entry.splitCommit ?? SUBMODULE_COPY.subtreeNone} · ${SUBMODULE_COPY.subtreeLastSync}: ${entry.lastSyncCommit}`
}
</script>

<template>
  <section :data-ui="NAMESPACE" class="subtree-group">
    <div class="subtree-group-header">
      <button type="button" :aria-expanded="open" :data-ui="`${NAMESPACE}.toggle`" class="subtree-group-toggle" @click="toggleOpen">
        <GcSectionLabel :label="SUBMODULE_COPY.subtreesHeading" />
        <span class="subtree-group-count">{{ subtreeState === 'ready' ? count : '—' }}</span>
        <GcIcon name="chevron" size="branch" :class="open ? '' : '-rotate-90'" class="subtree-group-chevron" />
      </button>
      <GcButton :data-ui="`${NAMESPACE}.add`" :aria-label="SUBMODULE_COPY.addSubtreeHeading" @click="openModal">{{ SUBMODULE_COPY.addSubtreeHeading }}</GcButton>
    </div>
    <div v-show="open" :data-ui="`${NAMESPACE}.list`">
      <p v-if="subtreeState === 'loading'" role="status" class="subtree-group-note">{{ SUBMODULE_COPY.subtreesLoading }}</p>
      <p v-else-if="subtreeError" role="alert" :data-ui="`${NAMESPACE}.error`" class="subtree-group-note text-red">{{ subtreeError.message }}</p>
      <p v-else-if="subtrees.length === 0" :data-ui="`${NAMESPACE}.empty`" class="subtree-group-note">{{ SUBMODULE_COPY.subtreesSidebarEmpty }}</p>
      <div v-for="entry in subtrees" :key="entry.prefix" :data-ui="`${NAMESPACE}.row`" class="subtree-group-row" :title="hoverDetail(entry)">
        <span :data-ui="`${NAMESPACE}.row.prefix`" class="subtree-group-row-prefix">{{ entry.prefix }}</span>
        <GcButton :data-ui="`${NAMESPACE}.row.pull`" :disabled="isPullPending(entry.prefix) || pullableRemoteUrl(entry) === null" @click="pull(entry)">{{ SUBMODULE_COPY.subtreePull }}</GcButton>
      </div>
      <p v-if="actionError" role="alert" :data-ui="`${NAMESPACE}.action-error`" class="subtree-group-note text-red">{{ actionError.message }}</p>
    </div>
    <GcModal :open="modalOpen" :title="SUBMODULE_COPY.addSubtreeHeading" role="dialog" @close="closeModal">
      <GcAddSubtreeForm ref="addForm" :namespace="`${NAMESPACE}.add-form`" :pending="isAddPending" @submit="submitAdd" />
    </GcModal>
  </section>
</template>

<style scoped>
.subtree-group { border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.subtree-group-header { display: flex; align-items: center; gap: var(--gc-size-6); padding: 0 var(--gc-size-6); }
.subtree-group-toggle { display: flex; align-items: center; gap: var(--gc-size-6); flex: 1; min-width: 0; padding: var(--gc-size-6) var(--gc-size-6); text-align: left; }
.subtree-group-count { font-size: var(--gc-size-10); color: var(--gc-tx2); }
.subtree-group-chevron { margin-left: auto; color: var(--gc-tx2); }
.subtree-group-note { padding: var(--gc-size-4) var(--gc-size-12); font-size: var(--gc-size-11); color: var(--gc-tx2); }
.subtree-group-row { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-6); padding: var(--gc-size-4) var(--gc-size-12); }
.subtree-group-row-prefix { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-11); }
</style>
