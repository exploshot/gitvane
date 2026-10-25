import { invoke } from '@tauri-apps/api/core'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

beforeEach(() => vi.clearAllMocks())

describe('repository ownership gaps IPC', () => {
  it('classifies a missing CODEOWNERS file as an empty state', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      state: 'available', since: 0, codeownersPath: null, files: [], directories: [],
    })
    expect(await getOwnershipGaps('/repository', 0)).toEqual({ state: 'absent' })
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('accepts an explicit absent CODEOWNERS result without a message', async () => {
    setActivePinia(createPinia())
    vi.mocked(invoke).mockResolvedValueOnce({ state: 'absent' })

    expect(await getOwnershipGaps('/repository', 0)).toEqual({ state: 'absent' })
    expect(invoke).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('accepts repository scoped uncovered files and directories', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      state: 'available', since: 0, codeownersPath: 'CODEOWNERS',
      files: [{ path: 'src/uncovered.rs', commitCount: 2, insertions: 12, deletions: 0 }],
      directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
    })
    const result = await getOwnershipGaps('/repository', 0)
    expect(invoke).toHaveBeenCalledWith('get_ownership_gaps', { repoPath: '/repository', since: 0 })
    expect(result.state).toBe('available')
    if (result.state !== 'available') throw new Error('ownership result unavailable')
    expect(result.files).toHaveLength(1)
    expect(result.files[0]?.path).toBe('src/uncovered.rs')
    expect(result.directories).toHaveLength(1)
  })

  it('returns a retryable ownership read error when IPC rejects or its payload is invalid', async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error('session lost'))
    expect((await getOwnershipGaps('/repository', 0)).state).toBe('readError')
    vi.mocked(invoke).mockResolvedValueOnce({ state: 'available', files: [] })
    expect((await getOwnershipGaps('/repository', 0)).state).toBe('readError')
  })

  it.each([INDEX_BUSY_ERROR_CODE, 'history_index_retry'])('keeps a missing CODEOWNERS read waiting while %s history workers are busy', async code => {
    setActivePinia(createPinia())
    vi.mocked(invoke).mockRejectedValueOnce({ code, message: 'workers busy' })
    expect(await getOwnershipGaps('/repository', 0)).toEqual({ state: 'indexBuilding' })
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it.each([
    { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older ownership request was superseded' },
    { ipcError: { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older ownership request was superseded' } },
  ])('rethrows a superseded ownership rejection without publishing a message', async reason => {
    setActivePinia(createPinia())
    vi.mocked(invoke).mockRejectedValueOnce(reason)
    await expect(getOwnershipGaps('/repository', 0)).rejects.toBe(reason)
    expect(invoke).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('preserves typed repository loss from the ownership IPC preflight', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      state: 'repositoryUnavailable',
      reason: 'ownership insights unavailable: repository is unavailable',
    })
    expect(await getOwnershipGaps('/repository', 0)).toEqual({
      state: 'repositoryUnavailable',
      reason: 'ownership insights unavailable: repository is unavailable',
    })
  })
})
