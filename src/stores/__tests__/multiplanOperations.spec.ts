import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { MultiplanApiError } from '@/api/multiplan'
import { useMultiplanOperationsStore } from '@/stores/multiplanOperations'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { multiplanExecution, multiplanSnapshot } from '@/tests/support/multiplanFixtures'
import type { FlowExecution } from '@/types/generated/bindings'

const api = vi.hoisted(() => ({
  approveMultiplanPr: vi.fn(), queuedMultiplanBuilds: vi.fn(), startMultiplanBuild: vi.fn(),
  showMultiplan: vi.fn(), multiplanApprovalStates: vi.fn(),
}))

vi.mock('@/api/ipcCommands', () => ({ commands: {} }))
vi.mock('@/api/multiplan', async importOriginal => ({
  ...await importOriginal<typeof import('@/api/multiplan')>(), ...api,
}))

const request = {
  multiplanId: 'multiplan-1', prId: 'pr-2', prKey: 'GV-2', repositoryPath: '/repo',
  targetBranch: 'refs/heads/GV-2', flowId: null,
}
const receipt = {
  approval: { prId: 'pr-2' },
  multiplanRevision: 2,
  buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
}

beforeEach(() => {
  vi.useFakeTimers()
  vi.resetAllMocks()
  setActivePinia(createPinia())
  const snapshot = multiplanSnapshot()
  snapshot.prs[0]!.status = 'ready-merge'
  api.showMultiplan.mockResolvedValue(snapshot)
  api.queuedMultiplanBuilds.mockResolvedValue([])
})
afterEach(() => { vi.useRealTimers() })

it('keeps blocked approval queued without starting a build', async () => {
  api.approveMultiplanPr.mockResolvedValue(receipt)
  const operations = useMultiplanOperationsStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  const tasks = useBackgroundTasksStore().tasks
  expect(tasks).toHaveLength(1)
  expect(tasks[0]).toMatchObject({ phase: 'queued', identityKey: JSON.stringify(['multiplan-1', 'pr-2']) })
  expect(api.startMultiplanBuild).not.toHaveBeenCalled()
})

it('keeps a refused blocked start queued and reuses its task when the dependency is ready', async () => {
  api.approveMultiplanPr.mockResolvedValue(receipt)
  api.queuedMultiplanBuilds.mockResolvedValue([{ prId: request.prId, buildState: receipt.buildState }])
  const refusal = new MultiplanApiError({ code: 'multiplan_build_blocked', message: 'Build blocked' })
  api.startMultiplanBuild.mockRejectedValueOnce(refusal)
  const operations = useMultiplanOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]!.id

  await expect(operations.start(request)).rejects.toBe(refusal)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'queued',
    identityKey: JSON.stringify([request.multiplanId, request.prId]) })
  expect(background.failures).toHaveLength(1)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]).toMatchObject({ severity: 'error', text: 'Build blocked',
    failure: { code: 'multiplan_build_blocked' } })
  expect(useToastStore().items).toHaveLength(0)

  const builds = await operations.refresh(request.multiplanId)
  expect(builds).toHaveLength(1)
  expect(api.startMultiplanBuild).toHaveBeenCalledTimes(1)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'queued' })

  api.queuedMultiplanBuilds.mockResolvedValue([{ prId: request.prId, buildState: { kind: 'ready' } }])
  let complete!: (value: FlowExecution) => void
  api.startMultiplanBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  await operations.refresh(request.multiplanId)
  await operations.refresh(request.multiplanId)
  expect(api.startMultiplanBuild).toHaveBeenCalledTimes(2)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'running' })
  const started = operations.start(request)
  expect(api.startMultiplanBuild).toHaveBeenCalledTimes(2)
  complete(multiplanExecution())
  await started
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('removes a refused queued build when the authoritative queue drops its approval', async () => {
  api.approveMultiplanPr.mockResolvedValue(receipt)
  const refusal = new MultiplanApiError({ code: 'multiplan_build_blocked', message: 'Build blocked' })
  api.startMultiplanBuild.mockRejectedValueOnce(refusal)
  const operations = useMultiplanOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]!.id

  await expect(operations.start(request)).rejects.toBe(refusal)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'queued' })
  const builds = await operations.refresh(request.multiplanId)
  expect(builds).toHaveLength(0)
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(api.startMultiplanBuild).toHaveBeenCalledTimes(1)
})

it.each(['completed', 'removed'] as const)(
  'clears a hydrated build refusal when the queued build is %s', async outcome => {
    api.queuedMultiplanBuilds.mockResolvedValue([{ prId: request.prId, buildState: receipt.buildState }])
    const operations = useMultiplanOperationsStore()
    const background = useBackgroundTasksStore()
    const builds = await operations.refresh(request.multiplanId)
    expect(builds).toHaveLength(1)
    expect(background.tasks).toHaveLength(1)
    const queuedTask = background.tasks[0]!
    expect(queuedTask.repoPath).toBeNull()

    const refusal = new MultiplanApiError({ code: 'multiplan_build_blocked', message: 'Build blocked' })
    api.startMultiplanBuild.mockRejectedValueOnce(refusal)
    await expect(operations.start(request)).rejects.toBe(refusal)
    expect(background.tasks).toHaveLength(1)
    expect(background.tasks[0]).toMatchObject({ id: queuedTask.id, phase: 'queued' })
    expect(background.failures).toHaveLength(1)
    expect(background.failures[0]).toMatchObject({ repoPath: queuedTask.repoPath,
      subject: queuedTask.subject, identityKey: queuedTask.identityKey })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(0)

    if (outcome === 'completed') {
      api.startMultiplanBuild.mockResolvedValue(multiplanExecution())
      await operations.start(request)
      expect(api.startMultiplanBuild).toHaveBeenCalledTimes(2)
    } else {
      api.queuedMultiplanBuilds.mockResolvedValue([])
      await operations.refresh(request.multiplanId)
      expect(api.startMultiplanBuild).toHaveBeenCalledTimes(1)
    }
    expect(background.tasks).toHaveLength(0)
    expect(background.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
)

it('reconstructs a queued Background task from persisted approval state', async () => {
  api.queuedMultiplanBuilds.mockResolvedValue([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }])
  const builds = await useMultiplanOperationsStore().refresh('multiplan-1')
  expect(builds).toHaveLength(1)
  const tasks = useBackgroundTasksStore().tasks
  expect(tasks).toHaveLength(1)
  expect(tasks[0]).toMatchObject({ phase: 'queued', identityKey: JSON.stringify(['multiplan-1', 'pr-2']) })
  expect(api.startMultiplanBuild).not.toHaveBeenCalled()
})

it('starts newly ready work once when the queue refreshes', async () => {
  api.approveMultiplanPr.mockResolvedValue(receipt)
  api.queuedMultiplanBuilds.mockResolvedValue([{ prId: 'pr-2', buildState: { kind: 'ready' } }])
  let complete!: (value: FlowExecution) => void
  api.startMultiplanBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  const operations = useMultiplanOperationsStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  const builds = await operations.refresh('multiplan-1')
  expect(builds).toHaveLength(1)
  await operations.refresh('multiplan-1')
  expect(api.startMultiplanBuild).toHaveBeenCalledTimes(1)
  const background = useBackgroundTasksStore()
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]?.phase).toBe('running')
  const started = operations.start(request)
  complete(multiplanExecution())
  await started
  expect(background.tasks).toHaveLength(0)
})

it('can start an approved build after the operations store is recreated', async () => {
  api.startMultiplanBuild.mockResolvedValue(multiplanExecution())
  await useMultiplanOperationsStore().start(request)
  expect(api.startMultiplanBuild).toHaveBeenCalledWith(
    'multiplan-1', 'GV-2', '/repo', 'refs/heads/GV-2', null,
  )
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
})

it('reuses the approved PR task when a manual start uses its display key', async () => {
  api.approveMultiplanPr.mockResolvedValue(receipt)
  let complete!: (value: FlowExecution) => void
  api.startMultiplanBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  const operations = useMultiplanOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]?.id
  const started = operations.start(request)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: queuedTask, phase: 'running',
    identityKey: JSON.stringify(['multiplan-1', 'pr-2']) })
  complete(multiplanExecution())
  await started
  expect(background.tasks).toHaveLength(0)
})

it('keeps an active build visible when refresh no longer includes its in-progress PR', async () => {
  api.approveMultiplanPr.mockResolvedValue(receipt)
  api.queuedMultiplanBuilds.mockResolvedValue([])
  let complete!: (value: FlowExecution) => void
  api.startMultiplanBuild.mockImplementation(() => new Promise<FlowExecution>(resolve => { complete = resolve }))
  const operations = useMultiplanOperationsStore()
  const background = useBackgroundTasksStore()
  await operations.approve(request, 1, 'a'.repeat(64))
  expect(background.tasks).toHaveLength(1)
  const taskId = background.tasks[0]?.id
  const started = operations.start(request)
  await operations.refresh('multiplan-1')
  await operations.refresh('multiplan-1')
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ id: taskId, phase: 'running' })
  complete(multiplanExecution())
  await started
  expect(background.tasks).toHaveLength(0)
})

it('publishes an unavailable execution to Message centre and fails its Background task', async () => {
  const execution = multiplanExecution('unavailable')
  execution.events.push({ sequence: 1, nodeId: 'worker', state: 'failed', outcome: 'Build admission refused',
    attempt: 1, atMs: 1 })
  api.startMultiplanBuild.mockResolvedValue(execution)
  await expect(useMultiplanOperationsStore().start(request)).rejects.toThrow('Build admission refused')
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
  const execution = multiplanExecution('waiting_gate_retry')
  execution.currentNodeId = 'gate'
  execution.events.push({ sequence: 1, nodeId: 'gate', state: 'waiting', outcome: 'failed',
    attempt: 1, atMs: 1 })
  api.startMultiplanBuild.mockResolvedValue(execution)
  const background = useBackgroundTasksStore()
  const fail = vi.spyOn(background, 'fail')
  const settle = vi.spyOn(background, 'settle')

  const started = useMultiplanOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]?.phase).toBe('running')
  await expect(started).rejects.toThrow('Multiplan build failed')
  expect(fail).toHaveBeenCalledTimes(1)
  expect(settle).not.toHaveBeenCalled()
  expect(background.tasks).toHaveLength(0)
  expect(background.failures).toHaveLength(1)
  expect(background.failures[0]?.message).toBe('Multiplan build failed')
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]).toMatchObject({ severity: 'error', text: 'Multiplan build failed',
    failure: { code: 'flow_agent_run_failed' } })
  expect(useToastStore().items).toHaveLength(0)
  expect(api.showMultiplan).not.toHaveBeenCalled()
})

it.each(['waiting_review', 'waiting_delivery'] as const)(
  'settles a build at the %s checkpoint without reporting an error', async state => {
    const execution = multiplanExecution(state)
    api.startMultiplanBuild.mockResolvedValue(execution)
    const background = useBackgroundTasksStore()
    const settle = vi.spyOn(background, 'settle')
    const fail = vi.spyOn(background, 'fail')

    await expect(useMultiplanOperationsStore().start(request)).resolves.toEqual(execution)
    expect(settle).toHaveBeenCalledTimes(1)
    expect(fail).not.toHaveBeenCalled()
    expect(background.tasks).toHaveLength(0)
    expect(background.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
)

it('publishes a completed cleanup after a failed author to Message centre', async () => {
  const execution = multiplanExecution()
  execution.events.push({ sequence: 1, nodeId: 'author', state: 'completed', outcome: 'failed',
    attempt: 1, atMs: 1 })
  execution.events.push({ sequence: 2, nodeId: 'cleanup', state: 'completed', outcome: 'cleanup',
    attempt: 1, atMs: 2 })
  api.startMultiplanBuild.mockResolvedValue(execution)
  const snapshot = multiplanSnapshot()
  snapshot.prs[0]!.status = 'needs-fix'
  api.showMultiplan.mockResolvedValue(snapshot)
  const background = useBackgroundTasksStore()
  const fail = vi.spyOn(background, 'fail')
  const settle = vi.spyOn(background, 'settle')

  const started = useMultiplanOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  await expect(started).rejects.toThrow('Multiplan build failed')
  expect(api.showMultiplan).toHaveBeenCalledWith('multiplan-1')
  expect(fail).toHaveBeenCalledTimes(1)
  expect(settle).not.toHaveBeenCalled()
  expect(background.failures).toHaveLength(1)
  expect(background.failures[0]?.message).toBe('Multiplan build failed')
  expect(background.tasks).toHaveLength(0)
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'error', text: 'Multiplan build failed',
    failure: { code: 'flow_agent_run_failed' } })
})

it('settles a recovered build despite an earlier failed author attempt', async () => {
  const execution = multiplanExecution()
  execution.events.push({ sequence: 1, nodeId: 'author', state: 'completed', outcome: 'failed',
    attempt: 1, atMs: 1 })
  execution.events.push({ sequence: 2, nodeId: 'alternate-author', state: 'completed', outcome: 'completed',
    attempt: 1, atMs: 2 })
  execution.events.push({ sequence: 3, nodeId: 'cleanup', state: 'completed', outcome: 'cleanup',
    attempt: 1, atMs: 3 })
  api.startMultiplanBuild.mockResolvedValue(execution)
  const background = useBackgroundTasksStore()
  const fail = vi.spyOn(background, 'fail')
  const settle = vi.spyOn(background, 'settle')

  const started = useMultiplanOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  await expect(started).resolves.toEqual(execution)
  expect(api.showMultiplan).toHaveBeenCalledWith('multiplan-1')
  expect(settle).toHaveBeenCalledTimes(1)
  expect(fail).not.toHaveBeenCalled()
  expect(background.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('fails a completed build when the approved PR is absent from the authoritative snapshot', async () => {
  api.startMultiplanBuild.mockResolvedValue(multiplanExecution())
  const snapshot = multiplanSnapshot()
  snapshot.prs = []
  api.showMultiplan.mockResolvedValue(snapshot)

  const background = useBackgroundTasksStore()
  const started = useMultiplanOperationsStore().start(request)
  expect(background.tasks).toHaveLength(1)
  await expect(started).rejects.toThrow('Multiplan build failed')
  expect(background.failures).toHaveLength(1)
  expect(useMessagesStore().items).toHaveLength(1)
})

it('loads the authoritative snapshot together with approval-state IPC results', async () => {
  const snapshot = multiplanSnapshot()
  api.showMultiplan.mockResolvedValue(snapshot)
  api.multiplanApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'changed' }])
  const operations = useMultiplanOperationsStore()
  await operations.loadSnapshot('multiplan-1')
  expect(api.showMultiplan).toHaveBeenCalledWith('multiplan-1')
  expect(api.multiplanApprovalStates).toHaveBeenCalledWith('multiplan-1')
  expect(operations.snapshot?.prs).toHaveLength(1)
  expect(operations.snapshot?.prs[0]?.contentHash).toBe('b'.repeat(64))
  expect(operations.approvalStates).toHaveLength(1)
  expect(operations.approvalStates[0]?.state).toBe('changed')
  expect(api.queuedMultiplanBuilds).toHaveBeenCalledWith('multiplan-1')
})

it('hydrates a queued build on load and removes it after the persisted queue changes', async () => {
  api.multiplanApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'approved' }])
  api.queuedMultiplanBuilds.mockResolvedValueOnce([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }]).mockResolvedValueOnce([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }]).mockResolvedValue([])
  const operations = useMultiplanOperationsStore()
  const background = useBackgroundTasksStore()

  await operations.loadSnapshot('multiplan-1')
  expect(background.tasks).toHaveLength(1)
  const queuedTask = background.tasks[0]?.id
  expect(background.tasks[0]).toMatchObject({ phase: 'queued',
    identityKey: JSON.stringify(['multiplan-1', 'pr-2']) })
  expect(api.startMultiplanBuild).not.toHaveBeenCalled()

  await operations.loadSnapshot('multiplan-1')
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]?.id).toBe(queuedTask)

  await operations.loadSnapshot('multiplan-1')
  expect(background.tasks).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(api.queuedMultiplanBuilds).toHaveBeenCalledTimes(3)
})

it('waits for queue reconciliation before reading the multiplan revision', async () => {
  let releaseQueue!: () => void
  const queueReady = new Promise<void>(resolve => { releaseQueue = resolve })
  api.queuedMultiplanBuilds.mockImplementation(async () => {
    await queueReady
    const reconciled = multiplanSnapshot()
    reconciled.multiplan.revision = 2
    api.showMultiplan.mockResolvedValue(reconciled)
    return []
  })
  api.multiplanApprovalStates.mockResolvedValue([])
  const operations = useMultiplanOperationsStore()

  const loading = operations.loadSnapshot('multiplan-1')
  expect(api.queuedMultiplanBuilds).toHaveBeenCalledTimes(1)
  expect(api.showMultiplan).not.toHaveBeenCalled()
  expect(api.multiplanApprovalStates).not.toHaveBeenCalled()

  releaseQueue()
  await loading
  expect(api.showMultiplan).toHaveBeenCalledTimes(1)
  expect(api.multiplanApprovalStates).toHaveBeenCalledTimes(1)
  expect(operations.snapshot?.multiplan.revision).toBe(2)
})

it('publishes a queue reconciliation failure to Message centre', async () => {
  api.queuedMultiplanBuilds.mockRejectedValue(new Error('Queue reconciliation failed'))
  const operations = useMultiplanOperationsStore()

  await expect(operations.loadSnapshot('multiplan-1')).rejects.toThrow('Queue reconciliation failed')
  expect(api.showMultiplan).not.toHaveBeenCalled()
  expect(api.multiplanApprovalStates).not.toHaveBeenCalled()
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]).toMatchObject({ severity: 'error',
    text: 'Queue reconciliation failed' })
  expect(useToastStore().items).toHaveLength(0)
})
