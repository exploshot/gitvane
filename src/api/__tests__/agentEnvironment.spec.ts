import { beforeEach, describe, expect, it, vi } from 'vitest'
import { getAgentEnvironmentStatus, pruneAgentEnvironments, rebuildAgentEnvironment } from '@/api/agentEnvironment'
import { AGENT_ENVIRONMENT_COPY } from '@/constants/agentEnvironment'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

const key = 'a'.repeat(64)

beforeEach(() => invoke.mockReset())

describe('agent environment IPC', () => {
  it('accepts a bounded status and invokes the repository scoped command', async () => {
    const status = { configured: true, snapshotKey: key, cached: true, entries: 1, bytes: 42, budgetBytes: 100 }
    invoke.mockResolvedValueOnce(status)
    await expect(getAgentEnvironmentStatus('/repo')).resolves.toEqual(status)
    expect(invoke).toHaveBeenCalledWith('get_agent_environment_status', { repoPath: '/repo' })
  })

  it('rejects an inconsistent cache status', async () => {
    invoke.mockResolvedValueOnce({ configured: false, snapshotKey: null, cached: true, entries: 0, bytes: 0, budgetBytes: 100 })
    await expect(getAgentEnvironmentStatus('/repo')).rejects.toThrow(AGENT_ENVIRONMENT_COPY.invalidResponse)
  })

  it('validates rebuild and prune responses', async () => {
    invoke.mockResolvedValueOnce(key).mockResolvedValueOnce(1)
    await expect(rebuildAgentEnvironment('/repo')).resolves.toBe(key)
    await expect(pruneAgentEnvironments()).resolves.toBe(1)
    expect(invoke).toHaveBeenNthCalledWith(1, 'rebuild_agent_environment', { repoPath: '/repo' })
    expect(invoke).toHaveBeenNthCalledWith(2, 'prune_agent_environments')
  })

  it('rejects malformed snapshot keys and prune counts', async () => {
    invoke.mockResolvedValueOnce('../cache').mockResolvedValueOnce(-1)
    await expect(rebuildAgentEnvironment('/repo')).rejects.toThrow(AGENT_ENVIRONMENT_COPY.invalidResponse)
    await expect(pruneAgentEnvironments()).rejects.toThrow(AGENT_ENVIRONMENT_COPY.invalidResponse)
  })
})
