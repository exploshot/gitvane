import { beforeEach, describe, expect, it, vi } from 'vitest'

const getRepositoryStatus = vi.hoisted(() => vi.fn())
const listDiffFiles = vi.hoisted(() => vi.fn())
const getDiffFile = vi.hoisted(() => vi.fn())
const cancelJob = vi.hoisted(() => vi.fn())

vi.mock('@/types/generated/bindings', () => ({
  commands: { getRepositoryStatus, listDiffFiles, getDiffFile, cancelJob },
}))

import { commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'

beforeEach(() => {
  getRepositoryStatus.mockReset()
  listDiffFiles.mockReset()
  getDiffFile.mockReset()
  cancelJob.mockReset()
  cancelJob.mockResolvedValue({ status: 'ok', data: {} })
})

describe('JobId read dispatch', () => {
  it('refresh after staging uses the new result and supersedes the prior caller', async () => {
    const commands = commandsForOwner({})
    const resolutions: Array<(value: unknown) => void> = []
    getRepositoryStatus.mockImplementation(() => new Promise(value => { resolutions.push(value) }))
    const first = { queryKey: 'status', sequence: 1 }
    const second = { queryKey: 'status', sequence: 2 }
    const one = commands.getRepositoryStatus('/repo', first)
    const two = commands.getRepositoryStatus('/repo', second)
    expect(one).not.toBe(two)
    expect(first).toEqual({ queryKey: 'status', sequence: 1 })
    expect(second).toEqual({ queryKey: 'status', sequence: 2 })
    expect(getRepositoryStatus).toHaveBeenCalledTimes(2)
    expect(cancelJob).toHaveBeenCalledWith({ job: first, reason: 'requestedByUser' })
    const superseded = await one
    expect(isSuperseded(superseded)).toBe(true)
    resolutions[0]?.({ status: 'ok', data: { staged: false } })
    resolutions[1]?.({ status: 'ok', data: { staged: true } })
    await expect(two).resolves.toEqual({ status: 'ok', data: { staged: true } })
  })

  it('keeps different repository and arguments separate', async () => {
    const commands = commandsForOwner({})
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
    expect(cancelJob).not.toHaveBeenCalled()
  })

  it('starts a new diff file immediately and supersedes the previous selection for one owner', async () => {
    let resolveFirst!: (value: unknown) => void
    getDiffFile.mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: { newPath: 'b.ts' } })
    const owner = commandsForOwner({})
    const firstJob = { queryKey: 'diff-a', sequence: 1 }
    const secondJob = { queryKey: 'diff-b', sequence: 2 }
    const first = owner.getDiffFile('/repo', { kind: 'workdirToIndex' }, 'a.ts', firstJob)
    const second = owner.getDiffFile('/repo', { kind: 'workdirToIndex' }, 'b.ts', secondJob)
    expect(getDiffFile).toHaveBeenCalledTimes(2)
    expect(cancelJob).toHaveBeenCalledWith({ job: firstJob, reason: 'requestedByUser' })
    expect(isSuperseded(await first)).toBe(true)
    await expect(second).resolves.toEqual({ status: 'ok', data: { newPath: 'b.ts' } })
    resolveFirst({ status: 'ok', data: { newPath: 'a.ts' } })
  })

  it('cancels the prior JobId for an identical diff summary request', async () => {
    let resolveFirst!: (value: unknown) => void
    listDiffFiles.mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: [] })
    const owner = commandsForOwner({})
    const target = { kind: 'workdirToIndex' } as const
    const firstJob = { queryKey: 'diff-summary', sequence: 1 }
    const secondJob = { queryKey: 'diff-summary', sequence: 2 }
    const first = owner.listDiffFiles('/repo', target, firstJob)
    const second = owner.listDiffFiles('/repo', target, secondJob)
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(cancelJob).toHaveBeenCalledWith({ job: firstJob, reason: 'requestedByUser' })
    expect(isSuperseded(await first)).toBe(true)
    await expect(second).resolves.toEqual({ status: 'ok', data: [] })
    resolveFirst({ status: 'ok', data: [] })
  })

  it('keeps different owners and query keys separate', async () => {
    const resolutions: Array<(value: unknown) => void> = []
    getRepositoryStatus.mockImplementation(() => new Promise(value => { resolutions.push(value) }))
    const firstOwner = commandsForOwner({})
    const secondOwner = commandsForOwner({})
    const first = firstOwner.getRepositoryStatus('/repo', { queryKey: 'first', sequence: 1 })
    const second = firstOwner.getRepositoryStatus('/repo', { queryKey: 'second', sequence: 2 })
    const other = secondOwner.getRepositoryStatus('/repo', { queryKey: 'first', sequence: 3 })
    expect(cancelJob).not.toHaveBeenCalled()
    for (const resolve of resolutions) resolve({ status: 'ok', data: {} })
    await expect(first).resolves.toEqual({ status: 'ok', data: {} })
    await expect(second).resolves.toEqual({ status: 'ok', data: {} })
    await expect(other).resolves.toEqual({ status: 'ok', data: {} })
  })
})
