import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { WORKTREE_COPY } from '@/constants/worktrees'
import type { IpcError, IpcErrorCode, RepositoryStatus, Worktree, WorktreeState } from '@/types/generated/bindings'

export const IPC_ERROR_CODES = [
  'repo', 'git', 'diff', 'staging', 'rebase', 'conflict', 'worktree',
  'store', 'migration', 'provider', 'agent', 'ipc', 'validation', 'unknown',
  'repository_uri_invalid', 'repository_endpoint_unsupported', 'remote_protocol', 'worktree_locked_by_agent', 'worktree_occupied_by_agent',
  'agent_lease_not_found', 'remote_connect', 'remote_daemon_artifact_unavailable', 'ssh_config', 'remote_directory',
  'git_directory_access_refused', 'non_regular_file_access_refused', 'executable_file_access_refused',
  'workdir_file_replaced',
  'credential', 'transport', 'checkout', 'commit', 'push_non_fast_forward', 'push_rejected',
  'graph_cursor', 'job_cancelled', 'job_not_found', 'scheduler_saturated', 'view_state_recovery',
  'working_file_stale', 'working_file_unsupported', 'working_file_published', 'working_file',
  'reset_refused', 'branch_rename_refused', 'tag_exists', 'tag_target_invalid',
  'patch_rejected', 'patch_path_refused', 'patch_conflict', 'worktree_lock_refused',
  'revert_refused', 'revert_conflict', 'revert_mainline_invalid', 'history_edit_refused',
  'worktree_removal_partially_succeeded',
] as const satisfies readonly IpcErrorCode[]

// NGG-221: fails typecheck the moment a Rust IpcErrorCode variant
// (src-tauri/src/error.rs) has no matching entry above.
type MissingIpcErrorCode = Exclude<IpcErrorCode, typeof IPC_ERROR_CODES[number]>
const ipcErrorCodesAreExhaustive: MissingIpcErrorCode extends never ? true : never = true
void ipcErrorCodesAreExhaustive

export function isIpcErrorCode(value: string): value is IpcErrorCode {
  return (IPC_ERROR_CODES as readonly string[]).includes(value)
}

export interface WorktreeRow {
  worktree: Worktree
  state: WorktreeState | null
  error: IpcError | null
}

export type WorktreeConfirmation = {
  kind: 'remove' | 'prune'
  repoPath: string
  paths: string[]
  generation: number
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function isNullableString(value: unknown): value is string | null {
  return value === null || typeof value === 'string'
}

export function isWorktree(value: unknown): value is Worktree {
  return isRecord(value) && typeof value.path === 'string' && value.path.trim().length > 0
    && isNullableString(value.branchName) && isNullableString(value.headOid)
    && typeof value.locked === 'boolean' && typeof value.prunable === 'boolean'
}

export function isWorktreeList(value: unknown): value is Worktree[] {
  return Array.isArray(value) && value.every(isWorktree)
    && new Set(value.map((worktree) => worktree.path)).size === value.length
}

function isRepositoryStatus(value: unknown): value is RepositoryStatus {
  return isRecord(value) && isNullableString(value.head) && isNullableString(value.headSha)
    && typeof value.detached === 'boolean' && Array.isArray(value.entries)
    && value.entries.every((entry: unknown) => isRecord(entry)
      && typeof entry.path === 'string' && isNullableString(entry.origPath)
      && typeof entry.indexStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.indexStatus)
      && typeof entry.worktreeStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.worktreeStatus))
}

export function isWorktreeState(value: unknown): value is WorktreeState {
  return isRecord(value) && isWorktree(value.worktree)
    && typeof value.isCurrent === 'boolean' && isRepositoryStatus(value.status)
}

export function worktreeError(reason: unknown): IpcError {
  if (isRecord(reason) && typeof reason.code === 'string' && typeof reason.message === 'string') {
    return { code: isIpcErrorCode(reason.code) ? reason.code : 'ipc', message: reason.message }
  }
  return { code: 'ipc', message: reason instanceof Error ? reason.message : WORKTREE_COPY.failed }
}
