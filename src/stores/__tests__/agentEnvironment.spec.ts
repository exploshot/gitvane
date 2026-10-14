import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useAgentEnvironmentStore } from '@/stores/agentEnvironment'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const mocks = vi.hoisted(() => ({
  getAgentEnvironmentStatus: vi.fn(),
  rebuildAgentEnvironment: vi.fn(),
  pruneAgentEnvironments: vi.fn(),
}))

vi.mock('@/api/agentEnvironment', () => mocks)

const key = 'a'.repeat(64)
const cached = { configured: true, snapshotKey: key, cached: true, entries: 1, bytes: 42, budgetBytes: 100 }
const uncached = { ...cached, cached: false, entries: 0, bytes: 0 }

beforeEach(() => {
  setActivePinia(createPinia())
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.getAgentEnvironmentStatus.mockResolvedValue(cached)
  mocks.rebuildAgentEnvironment.mockResolvedValue(key)
  mocks.pruneAgentEnvironments.mockResolvedValue(1)
})

describe('agent environment store', () => {
  it('loads status and invalidates the current snapshot before refreshing it', async () => {
    const environment = useAgentEnvironmentStore()
    await environment.open('/repo')
    expect(environment.status).toEqual(cached)
    mocks.getAgentEnvironmentStatus.mockResolvedValueOnce(uncached)
    await environment.rebuild('/repo')
    expect(mocks.rebuildAgentEnvironment).toHaveBeenCalledTimes(1)
    expect(mocks.rebuildAgentEnvironment).toHaveBeenCalledWith('/repo')
    expect(environment.status).toEqual(uncached)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('prunes the cache and refreshes the displayed status', async () => {
    const environment = useAgentEnvironmentStore()
    await environment.open('/repo')
    mocks.getAgentEnvironmentStatus.mockResolvedValueOnce(uncached)
    await environment.prune('/repo')
    expect(mocks.pruneAgentEnvironments).toHaveBeenCalledTimes(1)
    expect(environment.status).toEqual(uncached)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  })

  it('publishes a refusal to Messages while removing Background task progress', async () => {
    const environment = useAgentEnvironmentStore()
    mocks.getAgentEnvironmentStatus.mockRejectedValueOnce({ code: 'agent_environment_repository_unavailable', message: 'unavailable' })
    await environment.open('/repo')
    expect(environment.status).toBeNull()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toMatchObject([{ text: 'unavailable', severity: 'error' }])
  })

  it('ignores stale status after switching repositories', async () => {
    const environment = useAgentEnvironmentStore()
    let resolveFirst: ((value: typeof cached) => void) | undefined
    mocks.getAgentEnvironmentStatus.mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve }))
    const first = environment.open('/old')
    await environment.open('/new')
    resolveFirst?.(uncached)
    await first
    expect(environment.repositoryPath).toBe('/new')
    expect(environment.status).toEqual(cached)
    expect(useMessagesStore().items).toHaveLength(0)
  })
})
