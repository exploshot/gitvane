import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryStore } from '@/stores/repository'
import { useStacksStore } from '@/stores/stacks'
import type { DiffFile, DiffFileSummary, IpcError, Result, Stack, StackProviderProjection } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listDiffFiles: vi.fn(),
  getWorktreeWipDiff: vi.fn(),
  getStackProviderProjection: vi.fn(),
}))

vi.mock('@/types/generated/bindings', () => ({ commands }))

beforeEach(() => {
  setActivePinia(createPinia())
  Object.values(commands).forEach(command => command.mockReset())
})

describe('repository pane read actions', () => {
  it('forwards diff summary reads through the repository store', async () => {
    const response: Result<DiffFileSummary[], IpcError> = { status: 'ok', data: [] }
    commands.listDiffFiles.mockResolvedValue(response)

    const result = await useRepositoryStore().listDiffFiles('/repo', { kind: 'indexToHead' })

    expect(result).toBe(response)
    expect(commands.listDiffFiles).toHaveBeenCalledWith('/repo', { kind: 'indexToHead' }, null)
  })

  it('forwards worktree WIP reads through the repository store', async () => {
    const response: Result<DiffFile[], IpcError> = { status: 'ok', data: [] }
    commands.getWorktreeWipDiff.mockResolvedValue(response)

    const result = await useRepositoryStore().getWorktreeWipDiff('/repo-linked', 'main')

    expect(result).toBe(response)
    expect(commands.getWorktreeWipDiff).toHaveBeenCalledWith('/repo-linked', 'main')
  })

  it('forwards stack provider projection reads through the stacks store', async () => {
    const response: Result<StackProviderProjection, IpcError> = { status: 'ok', data: {} as StackProviderProjection }
    const stack = { id: 'stack' } as Stack
    commands.getStackProviderProjection.mockResolvedValue(response)

    const result = await useStacksStore().getStackProviderProjection('/repo', stack)

    expect(result).toBe(response)
    expect(commands.getStackProviderProjection).toHaveBeenCalledWith('/repo', stack)
  })
})
