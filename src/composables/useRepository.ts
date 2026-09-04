import { commands } from '@/types/generated/bindings'
import type { BranchRef, CommitNode, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

export function fetchCommitGraph(repoPath: string): Promise<Result<CommitNode[], IpcError>> {
  return commands.getCommitGraph(repoPath)
}

export function fetchBranches(repoPath: string): Promise<Result<BranchRef[], IpcError>> {
  return commands.listBranches(repoPath)
}

export function fetchRepositoryStatus(repoPath: string): Promise<Result<RepositoryStatus, IpcError>> {
  return commands.getRepositoryStatus(repoPath)
}
