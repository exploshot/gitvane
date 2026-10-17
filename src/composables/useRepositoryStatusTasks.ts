import type { Ref } from 'vue'
import { storeToRefs } from 'pinia'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useSubmodules } from '@/composables/useSubmodules'
import { useRepositoryStore } from '@/stores/repository'
import { SUBMODULE_COPY } from '@/constants/submodules'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'

export function useRepositoryStatusTasks(
  inspection: ReturnType<typeof useWorktreeInspection>,
  submodules: ReturnType<typeof useSubmodules>,
  submoduleActionPending: Ref<boolean>,
): void {
  const { repoPath } = storeToRefs(useRepositoryStore())
  const { path: inspectionPath, error: inspectionError, loading: inspectionLoading } = inspection
  const { listState: submoduleListState, listError: submoduleListError,
    inspectState: submoduleInspectState, inspectError: submoduleInspectError,
    selectedPath: submodulePath, subtreeState: submoduleSubtreeState,
    subtreeError: submoduleSubtreeError, actionError: submoduleActionError } = submodules
useStoreStatusTask({ kind: 'component-progress', active: () => inspectionLoading.value,
  repoPath: () => repoPath.value, subject: () => copy.loading,
  identityKey: () => inspectionPath.value, failure: () => inspectionError.value?.message ?? null,
  failureCode: () => inspectionError.value?.code ?? null, publishMessage: false })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleListState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.loading,
  failure: () => submoduleListError.value?.message ?? null,
  failureCode: () => submoduleListError.value?.code ?? null,
  retry: () => ({ available: () => submoduleListState.value !== 'loading', run: () => { void submodules.load() } }) })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleInspectState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.loadingInspection,
  identityKey: () => submodulePath.value, failure: () => submoduleInspectError.value?.message ?? null,
  failureCode: () => submoduleInspectError.value?.code ?? null,
  retry: () => { const path = submodulePath.value; return path === null ? null : {
    available: () => submodulePath.value === path, run: () => { void submodules.select(path) },
  } } })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleSubtreeState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.subtreesLoading,
  failure: () => submoduleSubtreeError.value?.message ?? null,
  failureCode: () => submoduleSubtreeError.value?.code ?? null, publishMessage: false,
  retry: () => ({ available: () => submoduleSubtreeState.value !== 'loading', run: () => { void submodules.loadSubtrees() } }) })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleActionPending.value,
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.actionPending,
  identityKey: () => submodulePath.value, failure: () => submoduleActionError.value?.message ?? null,
  failureCode: () => submoduleActionError.value?.code ?? null })
}
