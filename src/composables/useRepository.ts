import { commands } from '@/types/generated/bindings'
import type { BranchRef, CommitNode, DiffFile, DiffTarget, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'
import { isRepositoryChangeToken } from '@/constants/repositoryRefresh'

export function fetchCommitGraph(repoPath: string): Promise<Result<CommitNode[], IpcError>> {
  return commands.getCommitGraph(repoPath)
}

export function fetchBranches(repoPath: string): Promise<Result<BranchRef[], IpcError>> {
  return commands.listBranches(repoPath)
}

export function fetchRepositoryStatus(repoPath: string): Promise<Result<RepositoryStatus, IpcError>> {
  return commands.getRepositoryStatus(repoPath)
}

export function fetchDiff(repoPath: string, target: DiffTarget): Promise<Result<DiffFile[], IpcError>> {
  return commands.getDiff(repoPath, target)
}

export async function fetchRepositoryChangeTokenSeed(repoPath: string): Promise<string | null> {
  try {
    const result = await commands.getRepositoryChangeToken(repoPath)
    return result.status === 'ok' && isRepositoryChangeToken(result.data) ? result.data : null
  } catch {
    return null
  }
}
