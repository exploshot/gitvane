import { graphSeedFilterFor } from '@/composables/graphSeedFilter'
import { GRAPH_SEED_FILTER } from '@/constants/graphSeedFilter'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import type { BranchRef, CommitGraph, DiffFile, DiffFileSummary, DiffTarget, IpcError, JobId, JobProgress, RepositoryStatus, Result, SubmoduleInspection, SubmoduleListing, SubtreeListing } from '@/types/generated/bindings'
import { isRepositoryChangeToken, READ_LANE } from '@/constants/repositoryRefresh'
import type { ReadLane } from '@/constants/repositoryRefresh'
import { SUBMODULE_CANCELLATION_REASON } from '@/constants/submodules'
import { retryTransientRead } from '@/utils/ipcError'

export async function fetchCommitGraph(repoPath: string, pinnedSha: string | null, lane: ReadLane = READ_LANE.interactive): Promise<Result<CommitGraph, IpcError>> {
  let filter = graphSeedFilterFor(repoPath)
  for (let attempt = 0; attempt < GRAPH_SEED_FILTER.maxFetchAttempts; attempt += 1) {
    const result = await retryTransientRead(() => commands.getCommitGraph(repoPath, { seedFilter: filter, pinnedSha, lane }),
      { retryRepositoryChange: false })
    const current = graphSeedFilterFor(repoPath)
    if (JSON.stringify(filter) === JSON.stringify(current)) return result
    filter = current
  }
  return { status: 'error', error: { code: 'ipc', message: GRAPH_SEED_FILTER.refreshChanged } }
}

export function fetchBranches(repoPath: string): Promise<Result<BranchRef[], IpcError>> {
  return retryTransientRead(() => commands.listBranches(repoPath))
}

export function fetchRepositoryStatus(repoPath: string, job: JobId | null, owner: object): Promise<Result<RepositoryStatus, IpcError>> {
  return commandsForOwner(owner).getRepositoryStatus(repoPath, job)
}

export function fetchDiffFiles(repoPath: string, target: DiffTarget, job: JobId | null, owner: object): Promise<Result<DiffFileSummary[], IpcError>> {
  return retryTransientRead(() => commandsForOwner(owner).listDiffFiles(repoPath, target, job))
}

export function fetchDiffFile(repoPath: string, target: DiffTarget, path: string, job: JobId | null, owner: object): Promise<Result<DiffFile, IpcError>> {
  return retryTransientRead(() => commandsForOwner(owner).getDiffFile(repoPath, target, path, job))
}

export function fetchSubmodules(repoPath: string, job: JobId, owner: object): Promise<Result<SubmoduleListing, IpcError>> {
  return retryTransientRead(() => commandsForOwner(owner).listSubmodules(repoPath, job))
}

export function fetchSubmoduleInspection(repoPath: string, submodulePath: string, job: JobId, owner: object): Promise<Result<SubmoduleInspection, IpcError>> {
  return retryTransientRead(() => commandsForOwner(owner).inspectSubmodule(repoPath, submodulePath, job))
}

export function cancelSubmoduleJob(job: JobId): Promise<Result<JobProgress, IpcError>> {
  return commands.cancelJob({ job, reason: SUBMODULE_CANCELLATION_REASON })
}

export function fetchSubtrees(repoPath: string, job: JobId, owner: object): Promise<Result<SubtreeListing, IpcError>> {
  return retryTransientRead(() => commandsForOwner(owner).listSubtrees(repoPath, job))
}

export async function fetchRepositoryChangeTokenSeed(repoPath: string): Promise<string | null> {
  const result = await retryTransientRead(() => commands.getRepositoryChangeToken(repoPath))
  if (result.status === 'error') throw result.error
  return isRepositoryChangeToken(result.data) ? result.data : null
}
