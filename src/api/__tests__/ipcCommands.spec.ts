import { beforeEach, describe, expect, it, vi } from 'vitest'

const getRepositoryStatus = vi.hoisted(() => vi.fn())
const listDiffFiles = vi.hoisted(() => vi.fn())

vi.mock('@/types/generated/bindings', () => ({
  commands: { getRepositoryStatus, listDiffFiles },
}))

import { commands } from '@/api/ipcCommands'

beforeEach(() => {
  getRepositoryStatus.mockReset()
  listDiffFiles.mockReset()
})

describe('JobId read dispatch', () => {
  it('shares one promise and JobId for concurrent identical repository reads', async () => {
    let resolve: (value: unknown) => void = () => undefined
    getRepositoryStatus.mockImplementation(() => new Promise(value => { resolve = value }))
    const first = { queryKey: 'first', sequence: 1 }
    const second = { queryKey: 'second', sequence: 2 }
    const one = commands.getRepositoryStatus('/repo', first)
    const two = commands.getRepositoryStatus('/repo', second)
    expect(one).toBe(two)
    expect(second).toEqual(first)
    expect(getRepositoryStatus).toHaveBeenCalledOnce()
    resolve({ status: 'ok', data: {} })
    await expect(one).resolves.toEqual({ status: 'ok', data: {} })
  })

  it('keeps different repository and arguments in separate flights', async () => {
    getRepositoryStatus.mockResolvedValue({ status: 'ok', data: {} })
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    await Promise.all([
      commands.getRepositoryStatus('/repo-a', { queryKey: 'a', sequence: 1 }),
      commands.getRepositoryStatus('/repo-b', { queryKey: 'b', sequence: 2 }),
      commands.listDiffFiles('/repo-a', { kind: 'workdirToIndex' }, { queryKey: 'c', sequence: 3 }),
      commands.listDiffFiles('/repo-a', { kind: 'indexToHead' }, { queryKey: 'd', sequence: 4 }),
    ])
    expect(getRepositoryStatus).toHaveBeenCalledTimes(2)
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
  })
})
