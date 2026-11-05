import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { ProgrammeApiError } from '@/api/programme'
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
  const snapshot = programmeSnapshot()
  snapshot.prs[0]!.status = 'ready-merge'
  api.showProgramme.mockResolvedValue(snapshot)
  api.queuedProgrammeBuilds.mockResolvedValue([])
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

it('keeps a refused blocked start queued and reuses its task when the dependency is ready', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  api.queuedProgrammeBuilds.mockResolvedValue([{ prId: request.prId, buildState: receipt.buildState }])
  const refusal = new ProgrammeApiError({ code: 'programme_build_blocked', message: 'Build blocked' })
  api.startProgrammeBuild.mockRejectedValueOnce(refusal)
  const operations = useProgrammeOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]!.id

  await expect(operations.start(request)).rejects.toBe(refusal)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'queued',
    identityKey: JSON.stringify([request.programmeId, request.prId]) })
  expect(background.failures).toHaveLength(1)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]).toMatchObject({ severity: 'error', text: 'Build blocked',
    failure: { code: 'programme_build_blocked' } })
  expect(useToastStore().items).toHaveLength(0)

  const builds = await operations.refresh(request.programmeId)
  expect(builds).toHaveLength(1)
  expect(api.startProgrammeBuild).toHaveBeenCalledTimes(1)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'queued' })

  api.queuedProgrammeBuilds.mockResolvedValue([{ prId: request.prId, buildState: { kind: 'ready' } }])
  let complete!: (value: FlowExecution) => void
  api.startProgrammeBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  await operations.refresh(request.programmeId)
  await operations.refresh(request.programmeId)
  expect(api.startProgrammeBuild).toHaveBeenCalledTimes(2)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'running' })
  const started = operations.start(request)
  expect(api.startProgrammeBuild).toHaveBeenCalledTimes(2)
  complete(programmeExecution())
  await started
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('removes a refused queued build when the authoritative queue drops its approval', async () => {
  api.approveProgrammePr.mockResolvedValue(receipt)
  const refusal = new ProgrammeApiError({ code: 'programme_build_blocked', message: 'Build blocked' })
  api.startProgrammeBuild.mockRejectedValueOnce(refusal)
  const operations = useProgrammeOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]!.id

  await expect(operations.start(request)).rejects.toBe(refusal)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'queued' })
  const builds = await operations.refresh(request.programmeId)
  expect(builds).toHaveLength(0)
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(api.startProgrammeBuild).toHaveBeenCalledTimes(1)
})

it.each(['completed', 'removed'] as const)(
  'clears a hydrated build refusal when the queued build is %s', async outcome => {
    api.queuedProgrammeBuilds.mockResolvedValue([{ prId: request.prId, buildState: receipt.buildState }])
    const operations = useProgrammeOperationsStore()
    const background = useBackgroundTasksStore()
    const builds = await operations.refresh(request.programmeId)
    expect(builds).toHaveLength(1)
    expect(background.tasks).toHaveLength(1)
    const queuedTask = background.tasks[0]!
    expect(queuedTask.repoPath).toBeNull()

    const refusal = new ProgrammeApiError({ code: 'programme_build_blocked', message: 'Build blocked' })
    api.startProgrammeBuild.mockRejectedValueOnce(refusal)
    await expect(operations.start(request)).rejects.toBe(refusal)
    expect(background.tasks).toHaveLength(1)
    expect(background.tasks[0]).toMatchObject({ id: queuedTask.id, phase: 'queued' })
    expect(background.failures).toHaveLength(1)
    expect(background.failures[0]).toMatchObject({ repoPath: queuedTask.repoPath,
      subject: queuedTask.subject, identityKey: queuedTask.identityKey })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(0)

    if (outcome === 'completed') {
      api.startProgrammeBuild.mockResolvedValue(programmeExecution())
      await operations.start(request)
      expect(api.startProgrammeBuild).toHaveBeenCalledTimes(2)
    } else {
      api.queuedProgrammeBuilds.mockResolvedValue([])
      await operations.refresh(request.programmeId)
      expect(api.startProgrammeBuild).toHaveBeenCalledTimes(1)
    }
    expect(background.tasks).toHaveLength(0)
    expect(background.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
)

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

it('fails the Background task and publishes a failed gate checkpoint to Message centre', async () => {
  const execution = programmeExecution('waiting_gate_retry')
  execution.currentNodeId = 'gate'
  execution.events.push({ sequence: 1, nodeId: 'gate', state: 'waiting', outcome: 'failed',
    attempt: 1, atMs: 1 })
  api.startProgrammeBuild.mockResolvedValue(execution)
  const background = useBackgroundTasksStore()
  const fail = vi.spyOn(background, 'fail')
  const settle = vi.spyOn(background, 'settle')

  const started = useProgrammeOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]?.phase).toBe('running')
  await expect(started).rejects.toThrow('Programme build failed')
  expect(fail).toHaveBeenCalledTimes(1)
  expect(settle).not.toHaveBeenCalled()
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(1)
  expect(background.failures[0]?.message).toBe('Programme build failed')
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]).toMatchObject({ severity: 'error', text: 'Programme build failed',
    failure: { code: 'flow_agent_run_failed' } })
  expect(useToastStore().items).toHaveLength(0)
  expect(api.showProgramme).not.toHaveBeenCalled()
})

it.each(['waiting_review', 'waiting_delivery'] as const)(
  'settles a build at the %s checkpoint without reporting an error', async state => {
    const execution = programmeExecution(state)
    api.startProgrammeBuild.mockResolvedValue(execution)
    const background = useBackgroundTasksStore()
    const settle = vi.spyOn(background, 'settle')
    const fail = vi.spyOn(background, 'fail')

    await expect(useProgrammeOperationsStore().start(request)).resolves.toEqual(execution)
    expect(settle).toHaveBeenCalledTimes(1)
    expect(fail).not.toHaveBeenCalled()
    expect(background.tasks).toHaveLength(0)
    expect(background.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
)

it('publishes a completed cleanup after a failed author to Message centre', async () => {
  const execution = programmeExecution()
  execution.events.push({ sequence: 1, nodeId: 'author', state: 'completed', outcome: 'failed',
    attempt: 1, atMs: 1 })
  execution.events.push({ sequence: 2, nodeId: 'cleanup', state: 'completed', outcome: 'cleanup',
    attempt: 1, atMs: 2 })
  api.startProgrammeBuild.mockResolvedValue(execution)
  const snapshot = programmeSnapshot()
  snapshot.prs[0]!.status = 'needs-fix'
  api.showProgramme.mockResolvedValue(snapshot)
  const background = useBackgroundTasksStore()
  const fail = vi.spyOn(background, 'fail')
  const settle = vi.spyOn(background, 'settle')

  const started = useProgrammeOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  await expect(started).rejects.toThrow('Programme build failed')
  expect(api.showProgramme).toHaveBeenCalledWith('programme-1')
  expect(fail).toHaveBeenCalledTimes(1)
  expect(settle).not.toHaveBeenCalled()
  expect(background.failures).toHaveLength(1)
  expect(background.failures[0]?.message).toBe('Programme build failed')
  expect(background.tasks).toHaveLength(0)
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'error', text: 'Programme build failed',
    failure: { code: 'flow_agent_run_failed' } })
})

it('settles a recovered build despite an earlier failed author attempt', async () => {
  const execution = programmeExecution()
  execution.events.push({ sequence: 1, nodeId: 'author', state: 'completed', outcome: 'failed',
    attempt: 1, atMs: 1 })
  execution.events.push({ sequence: 2, nodeId: 'alternate-author', state: 'completed', outcome: 'completed',
    attempt: 1, atMs: 2 })
  execution.events.push({ sequence: 3, nodeId: 'cleanup', state: 'completed', outcome: 'cleanup',
    attempt: 1, atMs: 3 })
  api.startProgrammeBuild.mockResolvedValue(execution)
  const background = useBackgroundTasksStore()
  const fail = vi.spyOn(background, 'fail')
  const settle = vi.spyOn(background, 'settle')

  const started = useProgrammeOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  await expect(started).resolves.toEqual(execution)
  expect(api.showProgramme).toHaveBeenCalledWith('programme-1')
  expect(settle).toHaveBeenCalledTimes(1)
  expect(fail).not.toHaveBeenCalled()
  expect(background.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('fails a completed build when the approved PR is absent from the authoritative snapshot', async () => {
  api.startProgrammeBuild.mockResolvedValue(programmeExecution())
  const snapshot = programmeSnapshot()
  snapshot.prs = []
  api.showProgramme.mockResolvedValue(snapshot)

  const background = useBackgroundTasksStore()
  const started = useProgrammeOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  await expect(started).rejects.toThrow('Programme build failed')
  expect(background.failures).toHaveLength(1)
  expect(useMessagesStore().items).toHaveLength(1)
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
  expect(api.queuedProgrammeBuilds).toHaveBeenCalledWith('programme-1')
})

it('hydrates a queued build on load and removes it after the persisted queue changes', async () => {
  api.programmeApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'approved' }])
  api.queuedProgrammeBuilds.mockResolvedValueOnce([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }]).mockResolvedValueOnce([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }]).mockResolvedValue([])
  const operations = useProgrammeOperationsStore()
  const background = useBackgroundTasksStore()

  await operations.loadSnapshot('programme-1')
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]?.id
  expect(background.tasks[0]).toMatchObject({ phase: 'queued',
    identityKey: JSON.stringify(['programme-1', 'pr-2']) })
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()

  await operations.loadSnapshot('programme-1')
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]?.id).toBe(queuedTask)

  await operations.loadSnapshot('programme-1')
  expect(background.tasks).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(api.queuedProgrammeBuilds).toHaveBeenCalledTimes(3)
})

it('waits for queue reconciliation before reading the programme revision', async () => {
  let releaseQueue!: () => void
  const queueReady = new Promise<void>(resolve => { releaseQueue = resolve })
  api.queuedProgrammeBuilds.mockImplementation(async () => {
    await queueReady
    const reconciled = programmeSnapshot()
    reconciled.programme.revision = 2
    api.showProgramme.mockResolvedValue(reconciled)
    return []
  })
  api.programmeApprovalStates.mockResolvedValue([])
  const operations = useProgrammeOperationsStore()

  const loading = operations.loadSnapshot('programme-1')
  expect(api.queuedProgrammeBuilds).toHaveBeenCalledTimes(1)
  expect(api.showProgramme).not.toHaveBeenCalled()
  expect(api.programmeApprovalStates).not.toHaveBeenCalled()

  releaseQueue()
  await loading
  expect(api.showProgramme).toHaveBeenCalledTimes(1)
  expect(api.programmeApprovalStates).toHaveBeenCalledTimes(1)
  expect(operations.snapshot?.programme.revision).toBe(2)
})

it('publishes a queue reconciliation failure to Message centre', async () => {
  api.queuedProgrammeBuilds.mockRejectedValue(new Error('Queue reconciliation failed'))
  const operations = useProgrammeOperationsStore()

  await expect(operations.loadSnapshot('programme-1')).rejects.toThrow('Queue reconciliation failed')
  expect(api.showProgramme).not.toHaveBeenCalled()
  expect(api.programmeApprovalStates).not.toHaveBeenCalled()
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]).toMatchObject({ severity: 'error',
    text: 'Queue reconciliation failed' })
  expect(useToastStore().items).toHaveLength(0)
})
