import { describe, expect, it, vi } from 'vitest'
import { listRecentBusInbox } from '@/api/agentBus'
import { AGENT_BUS_PAGE_LIMIT, AGENT_BUS_RECENT_SEQUENCE } from '@/constants/agentBus'

const mocks = vi.hoisted(() => ({ listBusInbox: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = vi.fn() } }))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})

describe('agent bus API', () => {
  it('requests the recent page through the existing typed inbox command', async () => {
    const page = { rows: [], nextSeq: 0, hasMore: false }
    mocks.listBusInbox.mockResolvedValueOnce({ status: 'ok', data: page })
    await expect(listRecentBusInbox('human', AGENT_BUS_PAGE_LIMIT)).resolves.toEqual(page)
    expect(mocks.listBusInbox).toHaveBeenCalledWith({
      recipient: 'human', afterSeq: AGENT_BUS_RECENT_SEQUENCE, limit: AGENT_BUS_PAGE_LIMIT,
    })
  })
})
