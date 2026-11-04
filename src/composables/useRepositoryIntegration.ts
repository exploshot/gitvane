import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { useRepositoryOperation } from '@/composables/useRepositoryOperation'
import type { RepositorySurface } from '@/constants/repositoryView'
import { REBASE_MODE_SURFACE } from '@/constants/repositoryHeader'
import { useRepositoryStore } from '@/stores/repository'
import { useConflictStore } from '@/stores/conflict'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import { useCherryPickStore } from '@/stores/cherryPick'
import { useRebaseStore } from '@/stores/rebase'
import { useShellStore } from '@/stores/shell'

export function useRepositoryIntegration() {
const repository = useRepositoryStore()
const { repoPath, selectedSha } = storeToRefs(repository)
const shell = useShellStore()
const { repositorySurface: surface } = storeToRefs(shell)
const navigation = useRepositoryNavigation()
const integrationConflicts = useConflictStore()
const branchIntegration = useBranchIntegrationStore()
const cherryPick = useCherryPickStore()
watch([() => repository.activeTabId, repoPath, () => repository.loadState, () => repository.status], () => {
  const path = repoPath.value
  if (path !== null && repository.loadState === 'ready') void cherryPick.recover(path)
}, { immediate: true })
const integrationConflictPath = ref<string | null>(null)
const integrationConflictSourcePath = ref<string | null>(null)
watch([repoPath, () => repository.loadState], ([path, loadState]) => {
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  branchIntegration.end()
  void branchIntegration.recover(loadState === 'ready' ? path : null)
}, { immediate: true })
async function inspectRecoveredIntegration(index: number): Promise<void> {
  const session = branchIntegration.selectSession(index)
  if (session === null) return
  await inspectIntegrationConflicts(session.worktreePath, session.sourceWorktreePath)
}
async function inspectIntegrationConflicts(path: string, sourceWorktreePath: string | null): Promise<void> {
  const parent = repoPath.value
  if (parent === null) return
  if (sourceWorktreePath !== null || branchIntegration.mergeRequest !== null) {
    integrationConflictPath.value = path
    integrationConflictSourcePath.value = sourceWorktreePath
  } else if (path !== parent && repository.worktreeRows.some(row => row.worktree.path === path)) {
    const failure = await repository.openWorktreeWithNavigation(parent, path,
      () => navigation.openWorktree(parent, path))
    if (failure !== null) return
    integrationConflictPath.value = null
    integrationConflictSourcePath.value = null
  } else {
    integrationConflictPath.value = path === parent ? null : path
    integrationConflictSourcePath.value = null
  }
  shell.navigate({ view: 'repository', surface: 'conflicts' })
}
async function continueIntegrationRebase(): Promise<void> {
  const parent = repoPath.value
  if (parent === null) return
  const outcome = await branchIntegration.continueRebase()
  if (outcome === null) return
  if (outcome.kind === 'conflicted') {
    integrationConflictPath.value = outcome.worktreePath
    integrationConflictSourcePath.value = outcome.sourceWorktreePath
    if (outcome.sourceWorktreePath !== null
      && branchIntegration.rebaseRequest !== null && branchIntegration.rebasePause !== null) {
      await integrationConflicts.loadConflicts(outcome.worktreePath, null,
        { repoPath: parent, sourceWorktreePath: outcome.sourceWorktreePath,
          request: branchIntegration.rebaseRequest, pause: branchIntegration.rebasePause })
    }
    branchIntegration.dismiss()
    return
  }
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
async function abortIntegrationRebase(): Promise<void> {
  if (!await branchIntegration.abortRebase()) return
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
async function continueIntegrationMerge(): Promise<void> {
  if (!await branchIntegration.continueMerge()) return
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
async function abortIntegrationMerge(): Promise<void> {
  if (!await branchIntegration.abortMerge()) return
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
const modes = useRepositoryModes()
const rebase = useRebaseStore()
const operation = useRepositoryOperation()
const rebaseMode = computed(() => surface.value === REBASE_MODE_SURFACE)
const selectedShas = ref<ReadonlySet<string>>(new Set())
const rangeEnd = ref<string | null>(null)
const compareSha = computed(() => {
  if (rangeEnd.value !== null) return rangeEnd.value
  const [partner, extra] = [...selectedShas.value].filter(sha => sha !== selectedSha.value)
  return partner !== undefined && extra === undefined ? partner : null
})
function clearComparison(): void {
  selectedShas.value = new Set()
  rangeEnd.value = null
}
function toggleCommitSha(sha: string): void {
  const next = new Set(selectedShas.value)
  if (selectedSha.value !== null) next.add(selectedSha.value)
  if (next.has(sha)) next.delete(sha)
  else next.add(sha)
  selectedShas.value = next
  rangeEnd.value = null
}
function selectCommitRange(selection: { end: string; shas: readonly string[] }): void {
  selectedShas.value = new Set(selection.shas)
  rangeEnd.value = selection.end
}
watch([() => repository.activeTabId, repoPath, () => repository.loadGeneration], clearComparison)
watch(selectedSha, clearComparison)
function compareSelected(): void {
  const anchor = selectedSha.value
  const partner = compareSha.value
  if (anchor === null || partner === null) return
  clearComparison()
  modes.compareCommits(anchor, partner)
}
async function resolveOperation(): Promise<void> {
  const current = operation.value
  if (current?.kind === 'interactiveRebase') { shell.navigate({ view: 'repository', surface: REBASE_MODE_SURFACE }); return }
  const request = branchIntegration.rebaseRequest ?? branchIntegration.mergeRequest
  const index = request === null || integrationConflictPath.value !== null ? -1 : branchIntegration.sessions.findIndex(session =>
    session.request.sourceRef === request.sourceRef && session.request.targetRef === request.targetRef)
  if (index >= 0) { await inspectRecoveredIntegration(index); return }
  const outcome = branchIntegration.outcome
  if (request !== null && integrationConflictPath.value === null && outcome?.kind === 'conflicted') {
    await inspectIntegrationConflicts(outcome.worktreePath, outcome.sourceWorktreePath)
    return
  }
  shell.navigate({ view: 'repository', surface: 'conflicts' })
}
async function continueOperation(): Promise<void> {
  const current = operation.value
  if (current === null || !current.canContinue) return
  if (current.kind === 'cherryPick' && repoPath.value !== null) await cherryPick.run(repoPath.value, 'continue')
  else if (current.kind === 'rebase') await continueIntegrationRebase()
  else if (current.kind === 'merge') await continueIntegrationMerge()
  else if (current.kind === 'interactiveRebase' && repoPath.value !== null) await rebase.continuePlan(repoPath.value, repository.activeTabId)
}
async function abortOperation(): Promise<void> {
  const current = operation.value
  if (current === null || !current.canAbort) return
  if (current.kind === 'cherryPick' && repoPath.value !== null) await cherryPick.run(repoPath.value, 'abort')
  else if (current.kind === 'rebase') await abortIntegrationRebase()
  else if (current.kind === 'merge') await abortIntegrationMerge()
  else if (current.kind === 'interactiveRebase' && repoPath.value !== null) {
    rebase.requestAbort(repoPath.value)
    shell.navigate({ view: 'repository', surface: REBASE_MODE_SURFACE })
  }
}
async function skipOperation(): Promise<void> {
  const current = operation.value
  if (current?.kind === 'cherryPick' && current.canAbort && repoPath.value !== null) await cherryPick.run(repoPath.value, 'skip')
}
function selectView(target: RepositorySurface): void {
  if (target === 'conflicts' && operation.value !== null) { void resolveOperation(); return }
  shell.navigate({ view: 'repository', surface: target })
}

return {
  integrationConflicts, branchIntegration, integrationConflictPath, integrationConflictSourcePath, inspectRecoveredIntegration, inspectIntegrationConflicts, continueIntegrationRebase, abortIntegrationRebase, continueIntegrationMerge, abortIntegrationMerge, modes, rebase, operation, rebaseMode, selectedShas, rangeEnd, compareSha, clearComparison, toggleCommitSha, selectCommitRange, compareSelected, resolveOperation, continueOperation, abortOperation, skipOperation, selectView,
}
}
