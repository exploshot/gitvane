import { invoke } from '@tauri-apps/api/core'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { getOwnershipGaps } from '@/api/ownershipGaps'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

beforeEach(() => vi.clearAllMocks())

describe('repository ownership gaps IPC', () => {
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

  it('returns typed unavailable when the IPC session fails or payload is invalid', async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error('session lost'))
    expect((await getOwnershipGaps('/repository', 0)).state).toBe('repositoryUnavailable')
    vi.mocked(invoke).mockResolvedValueOnce({ state: 'available', files: [] })
    expect((await getOwnershipGaps('/repository', 0)).state).toBe('repositoryUnavailable')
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
