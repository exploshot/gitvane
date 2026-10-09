import { describe, expect, it, vi } from 'vitest'
import { getRepositoryPrInsights } from '@/api/repositoryInsights'

const mockCommands = vi.hoisted(() => ({ getRepositoryPrInsights: vi.fn() }))

vi.mock('@/types/generated/bindings', () => ({ commands: mockCommands }))

describe('repository PR insights IPC', () => {
  it('returns typed unavailable state when the IPC session is gone', async () => {
    mockCommands.getRepositoryPrInsights.mockRejectedValueOnce(new Error('session closed'))
    await expect(getRepositoryPrInsights('/missing')).resolves.toEqual({
      kind: 'unavailable', reason: 'remoteSession',
    })
  })

  it('passes through repository scoped insights', async () => {
    const state = { kind: 'available', insights: { providerRepositoryId: 'repository-1' } }
    mockCommands.getRepositoryPrInsights.mockResolvedValueOnce({ status: 'ok', data: state })
    await expect(getRepositoryPrInsights('/repo')).resolves.toEqual(state)
    expect(mockCommands.getRepositoryPrInsights).toHaveBeenCalledWith('/repo')
  })

  it('preserves a typed IPC failure instead of reporting session loss', async () => {
    const failure = { code: 'validation', message: 'Invalid repository path' }
    mockCommands.getRepositoryPrInsights.mockResolvedValueOnce({ status: 'error', error: failure })
    await expect(getRepositoryPrInsights('/repo')).rejects.toMatchObject({ ipcError: failure })
  })

  it('preserves a rejected typed IPC failure', async () => {
    const failure = { code: 'validation', message: 'Invalid repository path' }
    mockCommands.getRepositoryPrInsights.mockRejectedValueOnce(failure)
    await expect(getRepositoryPrInsights('/repo')).rejects.toBe(failure)
  })
})
