import { invoke } from '@tauri-apps/api/core'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import { ipcErrorCode, isJobCancelled, isJobSuperseded } from '@/utils/ipcError'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'

export type OwnershipGapFile = {
  path: string
  commitCount: number
  insertions: number
  deletions: number
}

export type OwnershipGapDirectory = {
  path: string
  uncoveredHotspotFiles: number
}

export type OwnershipGaps =
  | { state: 'available'; since: number; codeownersPath: string | null; files: OwnershipGapFile[]; directories: OwnershipGapDirectory[] }
  | { state: 'absent' }
  | { state: 'indexBuilding' }
  | { state: 'snapshotReplaced' }
  | { state: 'unavailable'; reason: string }
  | { state: 'repositoryUnavailable'; reason: string }
  | { state: 'readError'; reason: string }

function fields(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function nonnegative(value: unknown): value is number {
  return Number.isSafeInteger(value) && typeof value === 'number' && value >= 0
}

function file(value: unknown): value is OwnershipGapFile {
  return fields(value) && typeof value.path === 'string' && value.path.length > 0
    && nonnegative(value.commitCount) && nonnegative(value.insertions) && nonnegative(value.deletions)
}

function directory(value: unknown): value is OwnershipGapDirectory {
  return fields(value) && typeof value.path === 'string' && value.path.endsWith('/')
    && nonnegative(value.uncoveredHotspotFiles)
}

function ownershipGaps(value: unknown): value is OwnershipGaps {
  if (!fields(value)) return false
  if (value.state === 'indexBuilding' || value.state === 'snapshotReplaced') return true
  if (value.state === 'unavailable' || value.state === 'repositoryUnavailable') {
    return typeof value.reason === 'string' && value.reason.length > 0
  }
  return value.state === 'available' && Number.isSafeInteger(value.since)
    && (value.codeownersPath === null || typeof value.codeownersPath === 'string')
    && Array.isArray(value.files) && value.files.every(file)
    && Array.isArray(value.directories) && value.directories.every(directory)
}

export async function getOwnershipGaps(repoPath: string, since: number): Promise<OwnershipGaps> {
  try {
    const result = await invoke<unknown>('get_ownership_gaps', { repoPath, since })
    if (ownershipGaps(result)) return result.state === 'available' && result.codeownersPath === null
      ? { state: 'absent' } : result
  } catch (reason) {
    if (isJobSuperseded(reason)) throw reason
    if (ipcErrorCode(reason) === INDEX_BUSY_ERROR_CODE) return { state: 'indexBuilding' }
    if (isJobCancelled(reason)) return { state: 'snapshotReplaced' }
    return { state: 'readError', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
  }
  return { state: 'readError', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
}
