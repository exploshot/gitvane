<script setup lang="ts">
import { ref, shallowRef, watch } from 'vue'

import GcModal from '@/components/atoms/GcModal.vue'
import GcAddSubtreeForm from '@/components/molecules/GcAddSubtreeForm.vue'
import GcSubtreeList from '@/components/molecules/GcSubtreeList.vue'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import { SUBMODULE_COPY } from '@/constants/submodules'
import type { IpcError, SubtreeEntry } from '@/types/generated/bindings'

const props = defineProps<{
  repoPath: string | null
  subtrees: SubtreeEntry[]
  subtreeState: SubmoduleLoadState
  isPullPending: (prefix: string) => boolean
  actionError: IpcError | null
  isAddPending: boolean
}>()
const emit = defineEmits<{
  pull: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  add: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
}>()

const NAMESPACE = 'explorer-subtrees'
const addOpen = ref(false)
const addForm = ref<InstanceType<typeof GcAddSubtreeForm> | null>(null)
const pullEntry = shallowRef<SubtreeEntry | null>(null)
const pullRepoPath = ref<string | null>(null)

function openAdd(): void { addOpen.value = true }
function closeAdd(): void { addOpen.value = false; addForm.value?.reset() }
function submitAdd(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  emit('add', prefix, remoteUrl, gitRef, squash)
  closeAdd()
}
function closePull(): void { pullEntry.value = null; pullRepoPath.value = null }
function pullIsCurrent(): boolean {
  const selected = pullEntry.value
  return props.subtreeState === 'ready' && selected !== null && props.repoPath !== null && props.repoPath === pullRepoPath.value
    && props.subtrees.some(entry => entry.prefix === selected.prefix && entry.lastSyncCommit === selected.lastSyncCommit
      && entry.splitCommit === selected.splitCommit && entry.mainlineCommit === selected.mainlineCommit
      && entry.remoteHint === selected.remoteHint)
}
function requestPull(entry: SubtreeEntry): void {
  if (props.subtreeState !== 'ready' || props.repoPath === null || props.isPullPending(entry.prefix)) return
  pullEntry.value = { ...entry }
  pullRepoPath.value = props.repoPath
}
function confirmPull(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  if (!pullIsCurrent() || pullEntry.value?.prefix !== prefix || props.isPullPending(prefix)) return
  emit('pull', prefix, remoteUrl, gitRef, squash)
  closePull()
}
watch([() => props.repoPath, () => props.subtrees, () => props.subtreeState], () => {
  if (!pullIsCurrent()) closePull()
}, { deep: true, flush: 'sync' })

defineExpose({ openAdd, requestPull })
</script>

<template>
  <GcModal :open="pullEntry !== null" :title="SUBMODULE_COPY.subtreePull" @close="closePull">
    <GcSubtreeList v-if="pullEntry" :namespace="`${NAMESPACE}.pull-form`" :repo-path="pullRepoPath"
      :subtrees="[pullEntry]" subtree-state="ready" :subtree-error="null" :is-pull-pending="isPullPending"
      :action-error="actionError" @pull="confirmPull" />
  </GcModal>
  <GcModal :open="addOpen" :title="SUBMODULE_COPY.addSubtreeHeading" role="dialog" @close="closeAdd">
    <GcAddSubtreeForm ref="addForm" :namespace="`${NAMESPACE}.add-form`" :pending="isAddPending" @submit="submitAdd" />
  </GcModal>
</template>
