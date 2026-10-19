import type { Ref } from 'vue'
import { storeToRefs } from 'pinia'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useSubmodules } from '@/composables/useSubmodules'
import { useRepositoryStore } from '@/stores/repository'
import { SUBMODULE_COPY } from '@/constants/submodules'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import { isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'

function failureText(error: { code: string; message: string } | null): string | null {
  return error === null || isNonFailureOperation(error) || isTransientBusy(error) ? null : error.message
}

export function useRepositoryStatusTasks(
  inspection: ReturnType<typeof useWorktreeInspection>,
  submodules: ReturnType<typeof useSubmodules>,
  submoduleActionPending: Ref<boolean>,
): void {
  const { repoPath } = storeToRefs(useRepositoryStore())
  const { path: inspectionPath, loading: inspectionLoading } = inspection
  const { listState: submoduleListState, listError: submoduleListError,
    inspectState: submoduleInspectState, inspectError: submoduleInspectError,
    selectedPath: submodulePath, subtreeState: submoduleSubtreeState,
    subtreeError: submoduleSubtreeError, actionError: submoduleActionError } = submodules
useStoreStatusTask({ kind: 'component-progress', active: () => inspectionLoading.value,
  repoPath: () => repoPath.value, subject: () => copy.loading,
  identityKey: () => inspectionPath.value, publishMessage: false })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleListState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.loading,
  failure: () => failureText(submoduleListError.value),
  failureCode: () => submoduleListError.value?.code ?? null, publishMessage: false })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleInspectState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.loadingInspection,
  identityKey: () => submodulePath.value, failure: () => failureText(submoduleInspectError.value),
  failureCode: () => submoduleInspectError.value?.code ?? null, publishMessage: false })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleSubtreeState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.subtreesLoading,
  failure: () => failureText(submoduleSubtreeError.value),
  failureCode: () => submoduleSubtreeError.value?.code ?? null, publishMessage: false,
  retry: () => ({ available: () => submoduleSubtreeState.value !== 'loading', run: () => { void submodules.loadSubtrees() } }) })
useStoreStatusTask({ kind: 'component-progress', active: () => submoduleActionPending.value,
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.actionPending,
  identityKey: () => submodulePath.value, failure: () => failureText(submoduleActionError.value),
  failureCode: () => submoduleActionError.value?.code ?? null, publishMessage: false })
}
