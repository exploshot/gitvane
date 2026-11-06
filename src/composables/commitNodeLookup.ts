import { INDEX_POLL_MS } from '@/composables/useIndexedHistory'
import { INDEX_COPY } from '@/constants/indexedHistory'
import { SHELL_COPY } from '@/constants/copy'
import { isCommitNodeArray } from '@/stores/repository'
import { commands } from '@/api/ipcCommands'
import type { CommitNode, IpcError } from '@/types/generated/bindings'
import { isJobSuperseded, toIpcError } from '@/utils/ipcError'

const COMMIT_LOOKUP_RANGE_SIZE = 1

export type CommitNodeLookup =
  | { status: 'found'; node: CommitNode }
  | { status: 'missing' }
  | { status: 'pending' }
  | { status: 'stale' }
  | { status: 'failed'; error: IpcError }

interface CommitNodeLookupOptions {
  readStatus?: () => ReturnType<typeof commands.getCommitIndexStatus>
  pollIndex: boolean
}

export async function lookupCommitNode(
  repoPath: string, sha: string, isCurrent: () => boolean, options: CommitNodeLookupOptions,
): Promise<CommitNodeLookup> {
  const failed = (message: string): CommitNodeLookup => ({ status: 'failed', error: { code: 'validation', message } })
  const readStatus = options.readStatus ?? (() => commands.getCommitIndexStatus(repoPath, null, false))
  try {
    const status = await readStatus()
    if (!isCurrent()) return { status: 'stale' }
    if (status.status === 'error') return { status: 'failed', error: status.error }
    if (typeof status.data?.snapshot !== 'string' || typeof status.data.isComplete !== 'boolean') return failed(INDEX_COPY.invalidStatus)
    let index = { token: status.data.snapshot, complete: status.data.isComplete }
    while (isCurrent()) {
      const position = await commands.getCommitPosition(repoPath, index.token, sha)
      if (!isCurrent()) return { status: 'stale' }
      if (position.status === 'error') return { status: 'failed', error: position.error }
      if (position.data !== null) {
        if (!Number.isSafeInteger(position.data) || position.data < 0) return failed(INDEX_COPY.invalidPosition)
        const range = await commands.getCommitRange(repoPath, { snapshot: index.token, start: position.data, count: COMMIT_LOOKUP_RANGE_SIZE, pinnedSha: null })
        if (!isCurrent()) return { status: 'stale' }
        if (range.status === 'error') return { status: 'failed', error: range.error }
        if (range.data?.snapshot !== index.token || range.data.start !== position.data
          || !isCommitNodeArray(range.data.nodes) || range.data.nodes.length !== COMMIT_LOOKUP_RANGE_SIZE) return failed(INDEX_COPY.invalidRange)
        const node = range.data.nodes[0]
        return node?.sha === sha ? { status: 'found', node } : failed(INDEX_COPY.invalidRange)
      }
      if (index.complete) return { status: 'missing' }
      if (!options.pollIndex) return { status: 'pending' }
      await new Promise<void>(resolve => setTimeout(resolve, INDEX_POLL_MS))
      if (!isCurrent()) return { status: 'stale' }
      const progress = await commands.getCommitIndexProgress(repoPath, index.token)
      if (!isCurrent()) return { status: 'stale' }
      if (progress.status === 'error') return { status: 'failed', error: progress.error }
      if (progress.data?.snapshot !== index.token || typeof progress.data.isComplete !== 'boolean') return failed(INDEX_COPY.invalidStatus)
      index = { token: index.token, complete: progress.data.isComplete }
    }
    return { status: 'stale' }
  } catch (reason: unknown) {
    if (isJobSuperseded(reason)) return { status: 'stale' }
    return { status: 'failed', error: toIpcError(reason, SHELL_COPY.ipcFailed) }
  }
}
