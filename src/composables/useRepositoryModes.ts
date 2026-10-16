import { currentHeadOid } from '@/composables/useInteractiveRebaseAvailability'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { DIFF_COPY } from '@/constants/diff'
import { errorMessage } from '@/utils/ipcError'
import { commands } from '@/api/ipcCommands'

const COMPARE_COMMITS_TOAST_KEY = 'compare-commits'

export function useRepositoryModes() {
  const repository = useRepositoryStore()
  const rebase = useRebaseStore()
  const shell = useShellStore()
  const toasts = useToastStore()

  function headOid(): string {
    return currentHeadOid(repository)
  }

  function upstreamOid(): string {
    const upstream = repository.currentBranch?.upstream ?? null
    if (upstream === null) return ''
    return repository.remoteBranches.find(branch => branch.name === upstream || branch.fullName === upstream)?.targetSha ?? ''
  }

  function openInteractiveRebase(fromSha: string | null = null): void {
    const path = repository.repoPath
    if (path === null) return
    const request = rebase.requestPlan(path, { upstreamOid: fromSha ?? upstreamOid(), headOid: headOid() }, fromSha !== null)
    shell.navigate({ view: 'repository', surface: 'rebase' })
    if (request === 'prepared' && fromSha !== null) void rebase.buildPlan(path)
  }

  function leaveInteractiveRebase(): void {
    const path = repository.repoPath
    if (path !== null) rebase.discardPlan(path)
    shell.navigate({ view: 'repository', surface: 'graph' })
  }

  function compareRevisions(oldSha: string, newSha: string): void {
    if (repository.repoPath === null) return
    repository.selectUncommitted()
    repository.setDiffTarget({ kind: 'treeToTree', oldSha, newSha })
    shell.navigate({ view: 'repository', surface: 'compare' })
    if (oldSha !== '' && newSha !== '') void repository.loadDiff()
  }

  function compareWithCurrent(): void {
    compareRevisions(headOid(), repository.selectedSha ?? '')
  }

  async function compareCommits(first: string, second: string): Promise<void> {
    const path = repository.repoPath
    if (path === null) return
    const key = `${COMPARE_COMMITS_TOAST_KEY}:${JSON.stringify([path, [first, second].sort()])}`
    const tabId = repository.activeTabId
    const generation = repository.loadGeneration
    const isCurrent = () => repository.repoPath === path
      && repository.activeTabId === tabId && repository.loadGeneration === generation
    const fail = (message: string) => {
      if (isCurrent()) toasts.show({ key, kind: 'error', message })
    }
    const loadedFirst = repository.commitGraph.findIndex(node => node.sha === first)
    const loadedSecond = repository.commitGraph.findIndex(node => node.sha === second)
    if (loadedFirst >= 0 && loadedSecond >= 0) {
      const [older, newer] = loadedFirst > loadedSecond ? [first, second] : [second, first]
      useMessagesStore().dismissKey(key)
      compareRevisions(older, newer)
      return
    }
    try {
      const status = await commands.getCommitIndexStatus(path, null, false)
      if (!isCurrent()) return
      if (status.status === 'error') { fail(status.error.message); return }
      if (status.data === null) { fail(DIFF_COPY.compareUnavailable); return }
      const [firstPosition, secondPosition] = await Promise.all([
        commands.getCommitPosition(path, status.data.snapshot, first),
        commands.getCommitPosition(path, status.data.snapshot, second),
      ])
      if (!isCurrent()) return
      if (firstPosition.status === 'error') { fail(firstPosition.error.message); return }
      if (secondPosition.status === 'error') { fail(secondPosition.error.message); return }
      if (firstPosition.data === null || secondPosition.data === null) {
        fail(DIFF_COPY.compareUnavailable)
        return
      }
      const [older, newer] = firstPosition.data > secondPosition.data ? [first, second] : [second, first]
      useMessagesStore().dismissKey(key)
      compareRevisions(older, newer)
    } catch (reason) {
      fail(errorMessage(reason, DIFF_COPY.compareUnavailable))
    }
  }

  return { openInteractiveRebase, leaveInteractiveRebase, compareRevisions, compareWithCurrent, compareCommits }
}
