import { afterEach, describe, expect, it, vi } from 'vitest'
import { commands } from '@/types/generated/bindings'
import {
  getPoolHistoryRetention, setPoolHistoryRetention,
} from '@/api/poolHistoryRetention'

vi.mock('@/types/generated/bindings', () => ({ commands: {
  getPoolHistoryRetention: vi.fn(), setPoolHistoryRetention: vi.fn(),
} }))

const settings = {
  terminalRunAgeMs: 60_000,
  maxTerminalRuns: 5,
  bindingAgeMs: 30_000,
  maxBindings: 10,
  capacitySampleLimit: 2,
}

afterEach(() => vi.resetAllMocks())

describe('pool history retention IPC', () => {
  it('reads the typed persisted setting', async () => {
    vi.mocked(commands.getPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: settings })
    await expect(getPoolHistoryRetention()).resolves.toEqual(settings)
  })

  it('passes serialized settings to IPC', async () => {
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: settings })
    await expect(setPoolHistoryRetention(settings)).resolves.toEqual(settings)
    expect(commands.setPoolHistoryRetention).toHaveBeenCalledWith(JSON.stringify(settings))
  })

  it('keeps typed invalid setting errors', async () => {
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'error', error: {
      code: 'agent_history_invalid_retention_settings', message: 'invalid setting',
    } } as never)
    await expect(setPoolHistoryRetention({ ...settings, maxBindings: 0 }))
      .rejects.toMatchObject({
        ipcError: { code: 'agent_history_invalid_retention_settings' },
      })
    expect(commands.setPoolHistoryRetention).toHaveBeenCalledWith(JSON.stringify({ ...settings, maxBindings: 0 }))
  })

  it('reports a typed unavailable state when the immediate sweep fails', async () => {
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'error', error: {
      code: 'agent_history_storage_unavailable', message: 'sweep unavailable',
    } } as never)
    await expect(setPoolHistoryRetention(settings)).rejects.toMatchObject({
      ipcError: { code: 'agent_history_storage_unavailable' },
    })
    expect(commands.setPoolHistoryRetention).toHaveBeenCalledWith(JSON.stringify(settings))
  })
})
