import { beforeEach, describe, expect, it, vi } from 'vitest'
import { listFlows } from '@/api/flows'
import { resolvePreviewIdentity } from '@/api/preview'
import { setIpcFailureObserver } from '@/api/ipcCommands'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'

const mocks = vi.hoisted(() => ({
  listFlows: vi.fn(),
  resolvePreviewIdentity: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mocks) }
})

beforeEach(() => {
  mocks.listFlows.mockReset()
  mocks.resolvePreviewIdentity.mockReset()
})

describe('flow and preview IPC failure observation', () => {
  it('observes unavailable flow commands from an older backend', async () => {
    const onFailure = vi.fn()
    setIpcFailureObserver(() => onFailure)
    mocks.listFlows.mockRejectedValue(new Error('unknown command list_flows'))

    await expect(listFlows()).rejects.toThrow('unknown command list_flows')

    expect(onFailure).toHaveBeenCalledWith({ code: 'ipc', message: IPC_CONTRACT_COPY.recovery })
  })

  it('observes unavailable preview commands from an older backend', async () => {
    const onFailure = vi.fn()
    setIpcFailureObserver(() => onFailure)
    mocks.resolvePreviewIdentity.mockRejectedValue(new Error('unknown command resolve_preview_identity'))

    await expect(resolvePreviewIdentity('/repo', 'pr-1', 'revision-1'))
      .rejects.toThrow('unknown command resolve_preview_identity')

    expect(onFailure).toHaveBeenCalledWith({ code: 'ipc', message: IPC_CONTRACT_COPY.recovery })
  })
})
