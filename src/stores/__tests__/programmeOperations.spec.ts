import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'

import { useProgrammeOperationsStore } from '@/stores/programmeOperations'

const api = vi.hoisted(() => ({
  approveProgrammePr: vi.fn(),
  queuedProgrammeBuilds: vi.fn(),
  startProgrammeBuild: vi.fn(),
}))
const background = vi.hoisted(() => ({
  begin: vi.fn(() => 1),
  setPhase: vi.fn(),
  settle: vi.fn(),
  fail: vi.fn(),
  track: vi.fn(async (_start: unknown, run: () => Promise<unknown>) => run()),
}))

vi.mock('@/api/programme', () => api)
vi.mock('@/stores/backgroundTasks', () => ({ useBackgroundTasksStore: () => background }))

const request = {
  programmeId: 'programme-1', prKey: 'GV-2', repositoryPath: '/repo',
  targetBranch: 'refs/heads/GV-2', flowId: null,
}
const receipt = {
  approval: { prId: 'pr-2' },
  programmeRevision: 2,
  buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
}

beforeEach(() => {
  vi.clearAllMocks()
  setActivePinia(createPinia())
})

it('keeps blocked approval queued without starting a build', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  const operations = useProgrammeOperationsStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.begin).toHaveBeenCalledWith(expect.objectContaining({
    phase: 'queued', identityKey: JSON.stringify(['programme-1', 'pr-2']),
  }))
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()
})

it('reconstructs a queued Background task from persisted approval state', async () => {
  api.queuedProgrammeBuilds.mockResolvedValue([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }])
  const operations = useProgrammeOperationsStore()
  const builds = await operations.refresh('programme-1')
  expect(builds.length).toBe(1)
  expect(background.begin).toHaveBeenCalledWith(expect.objectContaining({
    phase: 'queued', identityKey: JSON.stringify(['programme-1', 'pr-2']),
  }))
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()
})

it('starts newly ready work once when the queue refreshes', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  api.queuedProgrammeBuilds.mockResolvedValue([{
    prId: 'pr-2', buildState: { kind: 'ready' },
  }])
  let complete: ((value: unknown) => void) | undefined
  api.startProgrammeBuild.mockImplementation(() => new Promise(resolve => { complete = resolve }))
  const operations = useProgrammeOperationsStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  const builds = await operations.refresh('programme-1')
  expect(builds.length).toBe(1)
  await operations.refresh('programme-1')
  expect(api.startProgrammeBuild).toHaveBeenCalledTimes(1)
  expect(background.setPhase).toHaveBeenCalledWith(1, 'running')
  expect(complete).toBeDefined()
  complete?.({ id: 'execution-1' })
  await vi.waitFor(() => expect(background.settle).toHaveBeenCalledWith(1))
})

it('can start an approved build after the operations store is recreated', async () => {
  api.startProgrammeBuild.mockResolvedValue({ id: 'execution-2' })
  const operations = useProgrammeOperationsStore()
  await operations.startByKey(request)
  expect(api.startProgrammeBuild).toHaveBeenCalledWith(
    'programme-1', 'GV-2', '/repo', 'refs/heads/GV-2', null,
  )
  expect(background.settle).toHaveBeenCalledWith(1)
})
