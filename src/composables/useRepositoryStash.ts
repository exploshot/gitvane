import { storeToRefs } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useStashStore } from '@/stores/stash'
import type { TabId } from '@/stores/workspace'
import type { ComputedRef, Ref } from 'vue'
import type { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import type { useSubmodules } from '@/composables/useSubmodules'

export function useRepositoryStash(
  inspection: ReturnType<typeof useWorktreeInspection>,
  submodules: ReturnType<typeof useSubmodules>,
  diffClosed: Ref<boolean>,
  repositoryUnavailable: ComputedRef<boolean>,
) {
const repository = useRepositoryStore()
const { repoPath, selectedSha, diffTarget, diffLoadState, diffFileSummaries } = storeToRefs(repository)
const shell = useShellStore()
const { repositorySurface: surface } = storeToRefs(shell)
const stashStore = useStashStore()
const stashRepoState = computed(() => stashStore.stateFor(repoPath.value))
const stashEntries = computed(() => stashRepoState.value.entries)
const stashListState = computed(() => stashRepoState.value.loadState)
const stashListError = computed(() => stashRepoState.value.loadError)
const stashMutationError = computed(() => stashRepoState.value.mutationError)
const isSaveStashPending = computed(() => stashRepoState.value.savePending)
function isStashActionPending(index: number): boolean { return stashStore.isPendingFor(repoPath.value, index) }
watch([repoPath, repositoryUnavailable, () => repository.loadState], ([path, unavailable, loadState]) => {
  if (path !== null && loadState === 'ready' && !unavailable) void stashStore.load(path)
}, { immediate: true })
function saveStash(message: string, includeUntracked: boolean): void {
  if (repoPath.value !== null) void stashStore.save(repoPath.value, message, includeUntracked)
}
function applyStash(index: number, oid: string): void {
  if (repoPath.value !== null) void stashStore.apply(repoPath.value, index, oid, false)
}
function popStash(index: number, oid: string): void {
  if (repoPath.value !== null) void stashStore.pop(repoPath.value, index, oid, false)
}
function dropStash(index: number, oid: string): void {
  if (repoPath.value !== null) void stashStore.drop(repoPath.value, index, oid)
}
type StashPreviewPart = 'tracked' | 'untracked'
interface StashPreview {
  oid: string
  parentOid: string
  untrackedParentOid: string | null
  repoPath: string
  tabId: TabId | null
  loadGeneration: number
}
const stashPreview = shallowRef<StashPreview | null>(null)
const stashPreviewPart = ref<StashPreviewPart>('tracked')
const activeStashPreview = computed(() => {
  const preview = stashPreview.value
  if (preview === null || surface.value !== 'compare' || repoPath.value !== preview.repoPath
    || repository.activeTabId !== preview.tabId || repository.loadGeneration !== preview.loadGeneration) return null
  const target = diffTarget.value
  return (target.kind === 'treeToTree' && target.oldSha === preview.parentOid && target.newSha === preview.oid)
    || (target.kind === 'emptyTreeToTree' && target.newSha === preview.untrackedParentOid) ? preview : null
})
watch([repoPath, () => repository.activeTabId, surface, diffTarget], () => {
  if (activeStashPreview.value === null) stashPreview.value = null
})
watch(selectedSha, () => { stashPreview.value = null })
async function showStashPart(part: StashPreviewPart, useUntrackedWhenEmpty = false): Promise<void> {
  const preview = stashPreview.value
  if (preview === null || repoPath.value !== preview.repoPath || repository.activeTabId !== preview.tabId
    || repository.loadGeneration !== preview.loadGeneration || surface.value !== 'compare') return
  if (part === 'untracked' && preview.untrackedParentOid === null) return
  stashPreviewPart.value = part
  repository.setDiffTarget(part === 'untracked' && preview.untrackedParentOid !== null
    ? { kind: 'emptyTreeToTree', newSha: preview.untrackedParentOid }
    : { kind: 'treeToTree', oldSha: preview.parentOid, newSha: preview.oid })
  const loading = repository.loadDiff()
  const generation = repository.diffGeneration
  await loading
  if (activeStashPreview.value !== preview || repository.diffGeneration !== generation) return
  if (useUntrackedWhenEmpty && part === 'tracked' && preview.untrackedParentOid !== null
    && diffLoadState.value === 'ready' && diffFileSummaries.value.length === 0) await showStashPart('untracked')
}
function selectStash(oid: string, parentOid: string, untrackedParentOid: string | null): void {
  if (repoPath.value === null) return
  submodules.clearInspection()
  inspection.close()
  shell.navigate({ view: 'repository', surface: 'compare' })
  stashPreview.value = { oid, parentOid, untrackedParentOid, repoPath: repoPath.value,
    tabId: repository.activeTabId, loadGeneration: repository.loadGeneration }
  diffClosed.value = false
  void showStashPart('tracked', true)
}

return {
  stashEntries, stashListState, stashListError, stashMutationError, isSaveStashPending, isStashActionPending, saveStash, applyStash, popStash, dropStash, stashPreview, stashPreviewPart, activeStashPreview, showStashPart, selectStash,
}
}
