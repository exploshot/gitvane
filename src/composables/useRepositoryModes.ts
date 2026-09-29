import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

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

  function historyPosition(sha: string): number {
    const loaded = repository.commitGraph.findIndex(node => node.sha === sha)
    return loaded >= 0 ? loaded : repository.indexedCommits.findIndex(node => node.sha === sha)
  }

  function compareCommits(first: string, second: string): void {
    const [older, newer] = historyPosition(first) > historyPosition(second) ? [first, second] : [second, first]
    compareRevisions(older, newer)
  }

  return { openInteractiveRebase, leaveInteractiveRebase, compareRevisions, compareWithCurrent, compareCommits }
}
