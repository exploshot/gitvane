<script setup lang="ts">
import { ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcAddSubtreeForm from '@/components/molecules/GcAddSubtreeForm.vue'
import GcSubtreeList from '@/components/molecules/GcSubtreeList.vue'
import GcSubmoduleInspector from '@/components/organisms/GcSubmoduleInspector.vue'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBMODULE_ISSUE_LABELS, SUBMODULE_PRESENCE_LABELS, SUBMODULE_TRUNCATION_LABELS } from '@/constants/submodules'
import type {
  IpcError, SubmoduleEntry, SubmoduleInspection, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry,
} from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'

const props = defineProps<{
  submodules: SubmoduleEntry[]
  submoduleState: SubmoduleLoadState
  submoduleError: IpcError | null
  submoduleIssues: SubmoduleIssue[]
  submoduleTruncation: SubmoduleTruncation | null
  selectedSubmodule: string | null
  submoduleEntry: SubmoduleEntry | null
  submoduleInspection: SubmoduleInspection | null
  submoduleInspectState: SubmoduleLoadState
  submoduleInspectError: IpcError | null
  submoduleIssuesFor: (path: string) => SubmoduleIssue[]
  submoduleOpenable: boolean
  submoduleActionPending: boolean
  submoduleActionError: IpcError | null
  repoPath: string | null
  subtrees: SubtreeEntry[]
  subtreeComplete?: boolean
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  isSubtreePullPending: (prefix: string) => boolean
  isAddSubtreePending: boolean
}>()
const emit = defineEmits<{
  selectSubmodule: [path: string]
  closeSubmodule: []
  retrySubmodule: []
  openSubmodule: [workdirPath: string]
  initSubmodule: []
  syncSubmoduleUrl: []
  updateSubmodule: []
  removeSubmodule: []
  pullSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  addSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  reloadSubmodules: []
}>()

const NAMESPACE = 'repo.settings.submodules'
const addSubtreeModalOpen = ref(false)
const addSubtreeRepoPath = ref<string | null>(null)
const addSubtreeForm = ref<InstanceType<typeof GcAddSubtreeForm> | null>(null)

function openAddSubtreeModal(): void {
  if (props.repoPath === null) return
  addSubtreeRepoPath.value = props.repoPath
  addSubtreeModalOpen.value = true
}
function closeAddSubtreeModal(): void {
  addSubtreeModalOpen.value = false
  addSubtreeRepoPath.value = null
  addSubtreeForm.value?.reset()
}
function submitAddSubtree(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  if (!addSubtreeModalOpen.value || addSubtreeRepoPath.value === null || addSubtreeRepoPath.value !== props.repoPath) {
    closeAddSubtreeModal()
    return
  }
  emit('addSubtree', prefix, remoteUrl, gitRef, squash)
}
function pullSubtree(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  emit('pullSubtree', prefix, remoteUrl, gitRef, squash)
}

watch(() => props.isAddSubtreePending, (pending, wasPending) => {
  if (wasPending && !pending && props.submoduleActionError === null) closeAddSubtreeModal()
})
watch(() => props.repoPath, closeAddSubtreeModal)
</script>

<template>
  <div :data-ui="NAMESPACE" class="submodule-settings">
    <section :data-ui="`${NAMESPACE}.list`" :aria-label="SUBMODULE_COPY.heading" class="submodule-settings-list">
      <header>
        <h3>{{ SUBMODULE_COPY.heading }}</h3>
        <button type="button" :data-ui="`${NAMESPACE}.refresh`" :disabled="repoPath === null || submoduleState === 'loading'" @click="emit('reloadSubmodules')">{{ SUBMODULE_COPY.refresh }}</button>
      </header>
      <p v-if="repoPath === null || submoduleState === 'idle'" :data-ui="`${NAMESPACE}.idle`">{{ SUBMODULE_COPY.idle }}</p>
      <div v-else-if="submoduleState === 'loading'" />
      <p v-else-if="submoduleError && !isSchedulerSaturated(submoduleError)" role="alert" :data-ui="`${NAMESPACE}.error`" class="text-red">{{ submoduleError.message }}</p>
      <template v-else>
        <p v-if="submodules.length === 0 && submoduleIssues.length === 0" :data-ui="`${NAMESPACE}.empty`">{{ SUBMODULE_COPY.empty }}</p>
        <section v-if="submoduleIssues.length > 0" :data-ui="`${NAMESPACE}.issues`" :aria-label="SUBMODULE_COPY.repositoryIssues">
          <p>{{ SUBMODULE_COPY.repositoryIssues }}</p>
          <p v-for="issue in submoduleIssues" :key="`${issue.path}:${issue.reason}`" :data-ui="`${NAMESPACE}.issue`"><span v-if="issue.path !== null">{{ issue.path }} · </span>{{ SUBMODULE_ISSUE_LABELS[issue.reason] }}</p>
        </section>
        <button v-for="submodule in submodules" :key="submodule.path" type="button" :data-ui="`${NAMESPACE}.submodule`" class="submodule-row" :aria-pressed="submodule.path === selectedSubmodule" @click="emit('selectSubmodule', submodule.path)">
          {{ submodule.path }} <small>{{ SUBMODULE_PRESENCE_LABELS[submodule.presence.kind] }}</small>
        </button>
        <p v-if="submoduleTruncation" role="status" :data-ui="`${NAMESPACE}.truncated`">{{ SUBMODULE_TRUNCATION_LABELS[submoduleTruncation] }}</p>
      </template>
    </section>
    <section :data-ui="`${NAMESPACE}.detail`" class="submodule-settings-detail">
      <GcSubmoduleInspector
        v-if="selectedSubmodule !== null"
        :path="selectedSubmodule" :entry="submoduleEntry" :inspection="submoduleInspection"
        :state="submoduleInspectState" :error="submoduleInspectError" :issues="submoduleIssuesFor(selectedSubmodule)"
        :openable="submoduleOpenable" :subtrees="subtrees" :subtree-complete="subtreeComplete" :subtree-state="subtreeState" :subtree-error="subtreeError"
        :repo-path="repoPath" :is-subtree-pull-pending="isSubtreePullPending"
        :action-pending="submoduleActionPending" :action-error="submoduleActionError"
        @close="emit('closeSubmodule')" @retry="emit('retrySubmodule')" @open="path => emit('openSubmodule', path)"
        @init="emit('initSubmodule')" @sync-url="emit('syncSubmoduleUrl')" @update="emit('updateSubmodule')" @remove="emit('removeSubmodule')"
        @pull-subtree="pullSubtree"
      />
      <p v-else :data-ui="`${NAMESPACE}.no-selection`">{{ SUBMODULE_COPY.noSelection }}</p>
    </section>
    <section :data-ui="`${NAMESPACE}.subtrees`" :aria-label="SUBMODULE_COPY.subtreesHeading" class="submodule-settings-subtrees">
      <header>
        <h3>{{ SUBMODULE_COPY.subtreesHeading }}</h3>
        <GcButton :data-ui="`${NAMESPACE}.subtrees.add`" :disabled="repoPath === null" @click="openAddSubtreeModal">{{ SUBMODULE_COPY.addSubtreeHeading }}</GcButton>
      </header>
      <GcSubtreeList
        :namespace="`${NAMESPACE}.subtrees`"
        :subtrees="subtrees" :subtree-complete="subtreeComplete" :subtree-state="subtreeState" :subtree-error="subtreeError"
        :repo-path="repoPath" :is-pull-pending="isSubtreePullPending" :action-error="submoduleActionError"
        @pull="pullSubtree"
      />
    </section>
    <GcModal :open="addSubtreeModalOpen" :title="SUBMODULE_COPY.addSubtreeHeading" @close="closeAddSubtreeModal">
      <GcAddSubtreeForm ref="addSubtreeForm" :namespace="`${NAMESPACE}.subtrees.add-form`" :pending="isAddSubtreePending" @submit="submitAddSubtree" />
    </GcModal>
  </div>
</template>

<style scoped>
.submodule-settings { display: flex; flex-direction: column; gap: var(--gc-size-18); min-width: 0; font-size: var(--gc-size-12); }
.submodule-settings-list header, .submodule-settings-subtrees header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); margin-bottom: var(--gc-size-10); }
.submodule-row { display: block; width: 100%; text-align: left; padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); }
.submodule-row[aria-pressed=true] { background: var(--gc-acbg); }
</style>
