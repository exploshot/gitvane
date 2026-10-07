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
const completed = { settings, sweep: { status: 'completed' } } as const

afterEach(() => vi.resetAllMocks())

describe('pool history retention IPC', () => {
  it('reads the typed setting with the last sweep outcome', async () => {
    vi.mocked(commands.getPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: completed })
    const outcome = await getPoolHistoryRetention()
    expect(outcome.settings).toEqual(settings)
    expect(outcome.sweep).toEqual({ status: 'completed' })
  })

  it('passes typed settings to IPC and returns the saved outcome', async () => {
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: completed })
    await expect(setPoolHistoryRetention(settings)).resolves.toEqual(completed)
    expect(commands.setPoolHistoryRetention).toHaveBeenCalledWith(settings)
  })

  it('keeps typed invalid setting errors', async () => {
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'error', error: {
      code: 'agent_history_invalid_retention_settings', message: 'invalid setting',
    } } as never)
    await expect(setPoolHistoryRetention({ ...settings, maxBindings: 0 }))
      .rejects.toMatchObject({
        ipcError: { code: 'agent_history_invalid_retention_settings' },
      })
    expect(commands.setPoolHistoryRetention).toHaveBeenCalledWith({ ...settings, maxBindings: 0 })
  })

  it('reports a saved setting separately from an immediate sweep failure', async () => {
    const outcome = { settings, sweep: {
      status: 'failed', reason: 'agent_history_storage_unavailable',
    } } as const
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: outcome })
    await expect(setPoolHistoryRetention(settings)).resolves.toEqual(outcome)
    expect(commands.setPoolHistoryRetention).toHaveBeenCalledWith(settings)
  })

  it('reports pending work from a saved setting', async () => {
    const pending = { settings, sweep: { status: 'pending' } } as const
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: pending })
    await expect(setPoolHistoryRetention(settings)).resolves.toEqual(pending)
  })

  it('reads a continuation failure after the setter returned pending', async () => {
    const pending = { settings, sweep: { status: 'pending' } } as const
    const failed = { settings, sweep: {
      status: 'failed', reason: 'agent_history_storage_unavailable',
    } } as const
    vi.mocked(commands.setPoolHistoryRetention).mockResolvedValue({ status: 'ok', data: pending })
    vi.mocked(commands.getPoolHistoryRetention)
      .mockResolvedValueOnce({ status: 'ok', data: pending })
      .mockResolvedValueOnce({ status: 'ok', data: failed })
    await expect(setPoolHistoryRetention(settings)).resolves.toEqual(pending)
    expect((await getPoolHistoryRetention()).sweep).toEqual(pending.sweep)
    expect((await getPoolHistoryRetention()).sweep).toEqual(failed.sweep)
  })
})
