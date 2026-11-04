import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { useProgrammeOperationsStore } from '@/stores/programmeOperations'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { programmeExecution, programmeSnapshot } from '@/tests/support/programmeFixtures'
import type { FlowExecution } from '@/types/generated/bindings'

const api = vi.hoisted(() => ({
  approveProgrammePr: vi.fn(), queuedProgrammeBuilds: vi.fn(), startProgrammeBuild: vi.fn(),
  listProgrammes: vi.fn(), showProgramme: vi.fn(), programmeApprovalStates: vi.fn(),
}))

vi.mock('@/api/ipcCommands', () => ({ commands: {} }))
vi.mock('@/api/programme', async importOriginal => ({
  ...await importOriginal<typeof import('@/api/programme')>(), ...api,
}))

const request = {
  programmeId: 'programme-1', prId: 'pr-2', prKey: 'GV-2', repositoryPath: '/repo',
  targetBranch: 'refs/heads/GV-2', flowId: null,
}
const receipt = {
  approval: { prId: 'pr-2' },
  programmeRevision: 2,
  buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
}

beforeEach(() => {
  vi.useFakeTimers()
  vi.resetAllMocks()
  setActivePinia(createPinia())
})
afterEach(() => { vi.useRealTimers() })

it('keeps blocked approval queued without starting a build', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  const operations = useProgrammeOperationsStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  const tasks = useBackgroundTasksStore().tasks
  expect(tasks).toHaveLength(1)
  expect(tasks[0]).toMatchObject({ phase: 'queued', identityKey: JSON.stringify(['programme-1', 'pr-2']) })
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()
})

it('reconstructs a queued Background task from persisted approval state', async () => {
  api.queuedProgrammeBuilds.mockResolvedValue([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }])
  const builds = await useProgrammeOperationsStore().refresh('programme-1')
  expect(builds).toHaveLength(1)
  const tasks = useBackgroundTasksStore().tasks
  expect(tasks).toHaveLength(1)
  expect(tasks[0]).toMatchObject({ phase: 'queued', identityKey: JSON.stringify(['programme-1', 'pr-2']) })
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()
})

it('starts newly ready work once when the queue refreshes', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  api.queuedProgrammeBuilds.mockResolvedValue([{ prId: 'pr-2', buildState: { kind: 'ready' } }])
  let complete!: (value: FlowExecution) => void
  api.startProgrammeBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  const operations = useProgrammeOperationsStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  const builds = await operations.refresh('programme-1')
  expect(builds).toHaveLength(1)
  await operations.refresh('programme-1')
  expect(api.startProgrammeBuild).toHaveBeenCalledTimes(1)
  const background = useBackgroundTasksStore()
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]?.phase).toBe('running')
  const started = operations.start(request)
  complete(programmeExecution())
  await started
  expect(background.tasks).toHaveLength(0)
})

it('can start an approved build after the operations store is recreated', async () => {
  api.startProgrammeBuild.mockResolvedValue(programmeExecution())
  await useProgrammeOperationsStore().start(request)
  expect(api.startProgrammeBuild).toHaveBeenCalledWith(
    'programme-1', 'GV-2', '/repo', 'refs/heads/GV-2', null,
  )
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
})

it('reuses the approved PR task when a manual start uses its display key', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  let complete!: (value: FlowExecution) => void
  api.startProgrammeBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  const operations = useProgrammeOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]?.id
  const started = operations.start(request)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'running',
    identityKey: JSON.stringify(['programme-1', 'pr-2']) })
  complete(programmeExecution())
  await started
  expect(background.tasks).toHaveLength(0)
})

it('keeps an active build visible when refresh no longer includes its in-progress PR', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  api.queuedProgrammeBuilds.mockResolvedValue([])
  let complete!: (value: FlowExecution) => void
  api.startProgrammeBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  const operations = useProgrammeOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const taskId = background.tasks[0]?.id
  const started = operations.start(request)
  await operations.refresh('programme-1')
  await operations.refresh('programme-1')
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: taskId, phase: 'running' })
  complete(programmeExecution())
  await started
  expect(background.tasks).toHaveLength(0)
})

it('publishes an unavailable execution to Message centre and fails its Background task', async () => {
  const execution = programmeExecution('unavailable')
  execution.events.push({ sequence: 1, nodeId: 'worker', state: 'failed', outcome: 'Build admission refused',
    attempt: 1, atMs: 1 })
  api.startProgrammeBuild.mockResolvedValue(execution)
  await expect(useProgrammeOperationsStore().start(request)).rejects.toThrow('Build admission refused')
  const background = useBackgroundTasksStore()
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(1)
  expect(background.failures[0]?.message).toBe('Build admission refused')
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'error', text: 'Build admission refused',
    failure: { code: 'flow_execution_unavailable' } })
  expect(useToastStore().items).toHaveLength(0)
})

it('loads the authoritative snapshot together with approval-state IPC results', async () => {
  const snapshot = programmeSnapshot()
  api.showProgramme.mockResolvedValue(snapshot)
  api.programmeApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'changed' }])
  const operations = useProgrammeOperationsStore()
  await operations.loadSnapshot('programme-1')
  expect(api.showProgramme).toHaveBeenCalledWith('programme-1')
  expect(api.programmeApprovalStates).toHaveBeenCalledWith('programme-1')
  expect(operations.snapshot?.prs).toHaveLength(1)
  expect(operations.snapshot?.prs[0]?.contentHash).toBe('b'.repeat(64))
  expect(operations.approvalStates).toHaveLength(1)
  expect(operations.approvalStates[0]?.state).toBe('changed')
})
