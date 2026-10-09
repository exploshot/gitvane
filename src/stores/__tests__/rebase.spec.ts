import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { REBASE_ACTIONS } from '@/constants/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useRebaseStore } from '@/stores/rebase'
import type { RebaseExecution, RebasePlan } from '@/types/generated/bindings'

const { commands } = vi.hoisted(() => ({ commands: {
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  buildRebasePlan: vi.fn(), parseRebasePlan: vi.fn(),
  executeRebasePlan: vi.fn(), continueRebasePlan: vi.fn(), listRebaseRecoveries: vi.fn(), abortRebase: vi.fn(),
} }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const path = '/rebase-test'
const plan: RebasePlan = {
  upstreamOid: 'upstream', headOid: 'head',
  steps: [
    { action: 'pick', commitOid: 'first', message: null },
    { action: 'edit', commitOid: 'second', message: null },
  ],
}
const paused: RebaseExecution = {
  sequencerHeadOid: 'replayed', appliedStepCount: 1,
  pause: { sequencerPath: '/sequencer', editCommitOid: 'second', nextStepIndex: 2 },
}
const failure = { code: 'rebase', message: 'Cannot apply the plan' }
const CHANGE_TOKEN = 'a'.repeat(40)

const TEST_TAB_ID = 'repository-test-tab'

beforeEach(() => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  vi.resetAllMocks()
  localStorage.clear()
  commands.buildRebasePlan.mockResolvedValue({ status: 'ok', data: structuredClone(plan) })
  commands.parseRebasePlan.mockImplementation(async (_path: string, candidate: RebasePlan) => ({
    status: 'ok', data: candidate,
  }))
  commands.executeRebasePlan.mockResolvedValue({ status: 'ok', data: paused })
  commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [] } })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
})

async function prepared() {
  const store = useRebaseStore()
  const session = store.sessionFor(path)
  session.upstreamOid = plan.upstreamOid
  session.headOid = plan.headOid
  await store.buildPlan(path)
  return { store, session }
}

describe('rebase store', () => {
  it('restores the exact retained plan and pause into a fresh repository session', async () => {
    const recovery = { plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready' }
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: recovery }] } })
    const store = useRebaseStore()
    await store.loadRecoveries(path)
    const session = store.sessionFor(path)
    expect(session.recoveries).toHaveLength(1)
    expect(session.plan).toEqual(plan)
    expect(session.execution).toEqual(paused)
    expect(session.recovery?.phase).toBe('edit')
    expect(session.upstreamOid).toBe(plan.upstreamOid)
    commands.continueRebasePlan.mockResolvedValue({ status: 'error', error: failure })
    await store.continuePlan(path)
    expect(commands.continueRebasePlan).toHaveBeenCalledWith(path, paused.pause)
  })

  it('requires current explicit abort confirmation and keeps retained data on failure', async () => {
    const recovery = { plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready' }
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: recovery }] } })
    const store = useRebaseStore()
    await store.loadRecoveries(path)
    await store.confirmAbort(path)
    expect(commands.abortRebase).not.toHaveBeenCalled()
    store.requestAbort(path)
    store.cancelAbort(path)
    await store.confirmAbort(path)
    expect(commands.abortRebase).not.toHaveBeenCalled()
    store.requestAbort(path)
    commands.abortRebase.mockResolvedValue({ status: 'error', error: failure })
    await store.confirmAbort(path)
    expect(commands.abortRebase).toHaveBeenCalledTimes(1)
    expect(commands.abortRebase).toHaveBeenCalledWith(path, paused.pause)
    expect(store.sessionFor(path).execution).toEqual(paused)
    expect(store.sessionFor(path).recovery).toEqual(recovery)
    expect(store.sessionFor(path).error).toEqual(failure)
  })

  it('invalidates abort confirmation on recovery refresh', async () => {
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: { plan, execution: paused,
      phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready' } }] } })
    const store = useRebaseStore()
    await store.loadRecoveries(path)
    store.requestAbort(path)
    expect(store.sessionFor(path).abortConfirmation).not.toBeNull()
    await store.loadRecoveries(path)
    await store.confirmAbort(path)
    expect(commands.abortRebase).not.toHaveBeenCalled()
  })

  it('refuses continuation for an interrupted application and abort for publishing', async () => {
    const store = useRebaseStore()
    const recovery = { plan, execution: paused, phase: 'applying', canContinue: false, canAbort: true, detail: 'Inspect first' }
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: recovery }] } })
    await store.loadRecoveries(path)
    await store.continuePlan(path)
    expect(commands.continueRebasePlan).not.toHaveBeenCalled()
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: { ...recovery, phase: 'publishing', canContinue: true, canAbort: false } }] } })
    await store.loadRecoveries(path)
    store.requestAbort(path)
    await store.confirmAbort(path)
    expect(commands.abortRebase).not.toHaveBeenCalled()
  })

  it('rejects malformed recovery capabilities and retains the previous validated list', async () => {
    const recovery = { plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready' }
    const store = useRebaseStore()
    commands.listRebaseRecoveries.mockResolvedValueOnce({ status: 'ok', data: { entries: [{ kind: 'available', value: recovery }] } })
    await store.loadRecoveries(path)
    commands.listRebaseRecoveries.mockResolvedValueOnce({ status: 'ok', data: { entries: [{ kind: 'available', value: { ...recovery, phase: 'aborted' } }] } })
    await store.loadRecoveries(path)
    expect(store.sessionFor(path).recoveries).toHaveLength(1)
    expect(store.sessionFor(path).recoveries[0]).toEqual(recovery)
    expect(store.sessionFor(path).recoveryError?.code).toBe('validation')
  })

  it('does not let a late discovery response replace a newer rebase operation', async () => {
    let resolve!: (value: unknown) => void
    commands.listRebaseRecoveries.mockReturnValue(new Promise(done => { resolve = done }))
    const store = useRebaseStore()
    const loading = store.loadRecoveries(path)
    const session = store.sessionFor(path)
    session.generation += 1
    session.plan = { ...plan, headOid: 'newer-plan' }
    resolve({ status: 'ok', data: { entries: [{ kind: 'available', value: { plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready' } }] } })
    await loading
    expect(session.plan.headOid).toBe('newer-plan')
    expect(session.execution).toBeNull()
  })

  it('rediscovers recoveries after closing an aborted pause during discovery', async () => {
    let resolveStale!: (value: unknown) => void
    commands.listRebaseRecoveries.mockReturnValueOnce(new Promise(done => { resolveStale = done }))
    commands.listRebaseRecoveries.mockResolvedValueOnce({ status: 'ok', data: { entries: [] } })
    const store = useRebaseStore()
    const session = store.sessionFor(path)
    const aborted = { plan, execution: paused, phase: 'aborted' as const, canContinue: false, canAbort: false, detail: 'Edits retained' }
    session.recovery = aborted
    session.plan = plan
    session.execution = paused
    session.upstreamOid = plan.upstreamOid
    session.headOid = plan.headOid
    const stale = store.loadRecoveries(path)
    expect(session.recoveryState).toBe('loading')
    store.closeAbortedRecovery(path)
    expect(commands.listRebaseRecoveries).toHaveBeenCalledTimes(2)
    await vi.waitFor(() => expect(session.recoveryState).toBe('ready'))
    expect(session.recovery).toBeNull()
    expect(session.execution).toBeNull()
    await store.buildPlan(path)
    expect(commands.buildRebasePlan).toHaveBeenCalledWith(path, plan.upstreamOid, plan.headOid)
    resolveStale({ status: 'ok', data: { entries: [{ kind: 'available', value: aborted }] } })
    await stale
    expect(session.recovery).toBeNull()
    expect(session.recoveryState).toBe('ready')
  })

  it('round trips the runtime population of all six actions through the payload', async () => {
    const { store, session } = await prepared()
    session.plan = {
      ...plan, steps: REBASE_ACTIONS.map((action) => ({ action, commitOid: action, message: null })),
    }
    const steps = session.plan.steps
    expect(steps).toHaveLength(6)
    for (const [index, step] of steps.entries()) {
      store.changeAction(path, index, step.action)
      if (step.action === 'reword') store.changeMessage(path, index, 'Replacement')
    }
    await store.executePlan(path)
    expect(commands.parseRebasePlan).toHaveBeenCalledTimes(1)
    const submitted = commands.parseRebasePlan.mock.calls[0][1] as RebasePlan
    expect(submitted.steps).toHaveLength(6)
    expect(submitted.steps.map((step) => step.action)).toEqual(REBASE_ACTIONS)
    expect(submitted.steps.find((step) => step.action === 'reword')?.message).toBe('Replacement')
    expect(commands.executeRebasePlan).toHaveBeenCalledWith(path, submitted)
  })

  it('sends reordered steps in the editor order', async () => {
    const { store, session } = await prepared()
    expect(session.plan?.steps).toHaveLength(2)
    store.moveStep(path, 1, -1)
    await store.executePlan(path)
    expect(commands.parseRebasePlan).toHaveBeenCalledTimes(1)
    const submitted = commands.parseRebasePlan.mock.calls[0][1] as RebasePlan
    expect(submitted.steps).toHaveLength(2)
    expect(submitted.steps.map((step) => step.commitOid)).toEqual(['second', 'first'])
  })

  it('executes exactly the plan returned by parse rather than the local draft', async () => {
    const { store, session } = await prepared()
    const accepted: RebasePlan = { ...plan, headOid: 'canonical-head' }
    commands.parseRebasePlan.mockResolvedValue({ status: 'ok', data: accepted })
    await store.executePlan(path)
    expect(commands.executeRebasePlan).toHaveBeenCalledTimes(1)
    expect(commands.executeRebasePlan.mock.calls[0][1]).toBe(accepted)
    expect(session.plan?.headOid).toBe(plan.headOid)
  })

  it('does not execute a rejected or malformed parsed plan', async () => {
    const { store, session } = await prepared()
    commands.parseRebasePlan.mockResolvedValueOnce({ status: 'error', error: failure })
    await store.executePlan(path)
    expect(session.error).toEqual(failure)
    commands.parseRebasePlan.mockResolvedValueOnce({ status: 'ok', data: { steps: [] } })
    await store.executePlan(path)
    expect(commands.parseRebasePlan).toHaveBeenCalledTimes(2)
    expect(session.error?.code).toBe('validation')
    expect(commands.executeRebasePlan).not.toHaveBeenCalled()
    expect(session.plan).toEqual(plan)
  })

  it('continues using the exact received pause and preserves pause and plan on typed failure', async () => {
    const { store, session } = await prepared()
    await store.executePlan(path)
    commands.continueRebasePlan.mockResolvedValue({ status: 'error', error: failure })
    await store.continuePlan(path)
    expect(commands.continueRebasePlan).toHaveBeenCalledTimes(1)
    expect(commands.continueRebasePlan).toHaveBeenCalledWith(path, paused.pause)
    expect(session.error).toEqual(failure)
    expect(session.execution).toEqual(paused)
    expect(session.plan).toEqual(plan)
    expect(session.busy).toBe(false)
  })

  it('preserves the plan on execution failure and prevents unsafe execution retries', async () => {
    const { store, session } = await prepared()
    commands.executeRebasePlan.mockResolvedValue({ status: 'error', error: failure })
    await store.executePlan(path)
    expect(session.error).toEqual(failure)
    expect(session.plan).toEqual(plan)
    expect(session.executionFailed).toBe(true)
    await store.executePlan(path)
    await store.buildPlan(path)
    expect(commands.executeRebasePlan).toHaveBeenCalledTimes(1)
    expect(commands.buildRebasePlan).toHaveBeenCalledTimes(1)
  })

  it('surfaces rejected invocations without losing the paused state', async () => {
    const { store, session } = await prepared()
    await store.executePlan(path)
    commands.continueRebasePlan.mockRejectedValue(new Error('Disconnected'))
    await store.continuePlan(path)
    expect(session.error).toEqual({ code: 'ipc', message: 'Disconnected' })
    expect(session.execution).toEqual(paused)
    expect(session.busy).toBe(false)
  })

  it('keeps a delayed pause attached to its repository and suppresses duplicate mutations', async () => {
    const { store, session } = await prepared()
    let resolve!: (result: unknown) => void
    commands.executeRebasePlan.mockReturnValue(new Promise((done) => { resolve = done }))
    const executing = store.executePlan(path)
    await Promise.resolve()
    const other = store.sessionFor('/other')
    await store.executePlan(path)
    store.moveStep(path, 1, -1)
    resolve({ status: 'ok', data: paused })
    await executing
    expect(commands.executeRebasePlan).toHaveBeenCalledTimes(1)
    expect(session.execution).toEqual(paused)
    expect(session.plan).toEqual(plan)
    expect(other.execution).toBeNull()
    expect(other.plan).toBeNull()
  })

  it('refreshes the active repository after continuation completes', async () => {
    const { store, session } = await prepared()
    await store.executePlan(path)
    const repository = useRepositoryStore()
    repository.repoPath = path
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
    commands.getRepositoryStatus.mockResolvedValue({
      status: 'ok', data: { head: 'main', headSha: 'new-head', detached: false, entries: [] },
    })
    commands.continueRebasePlan.mockResolvedValue({ status: 'ok', data: { ...paused, pause: null } })
    await store.continuePlan(path)
    expect(session.execution?.pause).toBeNull()
    expect(repository.loadState).toBe('ready')
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(1)
    expect(commands.getCommitGraph).toHaveBeenCalledWith(path, { seedFilter: null, pinnedSha: null, lane: 'interactive' })
    expect(repository.status?.headSha).toBe('new-head')
  })

  it('preserves the previous plan on a failed build', async () => {
    const { store, session } = await prepared()
    commands.buildRebasePlan.mockResolvedValue({ status: 'error', error: failure })
    await store.buildPlan(path)
    expect(session.error).toEqual(failure)
    expect(session.plan).toEqual(plan)
    expect(session.busy).toBe(false)
  })

  it('rejects malformed execution data without displaying completion', async () => {
    const { store, session } = await prepared()
    commands.executeRebasePlan.mockResolvedValue({ status: 'ok', data: { pause: null } })
    await store.executePlan(path)
    expect(commands.executeRebasePlan).toHaveBeenCalledTimes(1)
    expect(session.error?.code).toBe('validation')
    expect(session.execution).toBeNull()
    expect(session.executionFailed).toBe(true)
    expect(session.plan).toEqual(plan)
  })

  it('ignores a superseded build response by generation', async () => {
    const store = useRebaseStore()
    const session = store.sessionFor(path)
    let resolve!: (result: unknown) => void
    commands.buildRebasePlan.mockReturnValue(new Promise((done) => { resolve = done }))
    const loading = store.buildPlan(path)
    session.generation++
    session.busy = false
    resolve({ status: 'ok', data: plan })
    await loading
    expect(commands.buildRebasePlan).toHaveBeenCalledTimes(1)
    expect(session.plan).toBeNull()
  })
})
