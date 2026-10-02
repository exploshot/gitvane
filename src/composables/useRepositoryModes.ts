import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { commands } from '@/types/generated/bindings'

export function useRepositoryModes() {
  const repository = useRepositoryStore()
  const rebase = useRebaseStore()
  const shell = useShellStore()

  function headOid(): string {
    return repository.currentBranch?.targetSha ?? repository.status?.headSha ?? ''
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
    const loadedFirst = repository.commitGraph.findIndex(node => node.sha === first)
    const loadedSecond = repository.commitGraph.findIndex(node => node.sha === second)
    if (loadedFirst >= 0 && loadedSecond >= 0) {
      const [older, newer] = loadedFirst > loadedSecond ? [first, second] : [second, first]
      compareRevisions(older, newer)
      return
    }
    const status = await commands.getCommitIndexStatus(path, null, false)
    if (status.status !== 'ok' || status.data === null) return
    const [firstPosition, secondPosition] = await Promise.all([
      commands.getCommitPosition(path, status.data.snapshot, first),
      commands.getCommitPosition(path, status.data.snapshot, second),
    ])
    if (firstPosition.status !== 'ok' || secondPosition.status !== 'ok'
      || firstPosition.data === null || secondPosition.data === null) return
    const [older, newer] = firstPosition.data > secondPosition.data ? [first, second] : [second, first]
    compareRevisions(older, newer)
  }

  return { openInteractiveRebase, leaveInteractiveRebase, compareRevisions, compareWithCurrent, compareCommits }
}
