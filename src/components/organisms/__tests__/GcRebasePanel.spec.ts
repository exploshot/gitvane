import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRebaseStep from '@/components/molecules/GcRebaseStep.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import { REBASE_ACTIONS, REBASE_COPY, REBASE_RANGE_CONTAINS_MERGE_CODE, REBASE_RECOVERY_UNAVAILABLE_REASONS, REBASE_STEP_PAGE_SIZE } from '@/constants/rebase'
import { useRebaseStore } from '@/stores/rebase'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import type { MergeConflict, RebaseExecution, RebasePlan } from '@/types/generated/bindings'

const { commands } = vi.hoisted(() => ({ commands: {
  buildRebasePlan: vi.fn(), parseRebasePlan: vi.fn(),
  executeRebasePlan: vi.fn(), continueRebasePlan: vi.fn(), listRebaseRecoveries: vi.fn(), abortRebase: vi.fn(),
  getMergeConflicts: vi.fn(), resolveMergeConflicts: vi.fn(),
} }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.resetAllMocks(); commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [] } }); commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [] }) })

const path = '/rebase-ui'
const fileMode = 33188
const encoder = new TextEncoder()
const rebaseConflict: MergeConflict = {
  path: 'rebase.txt', ancestor: null,
  ours: { oid: 'ours', mode: fileMode, content: Array.from(encoder.encode('one\n')) },
  theirs: { oid: 'theirs', mode: fileMode, content: Array.from(encoder.encode('two\n')) },
  hunks: [],
  editor: { content: Array.from(encoder.encode('one\n')), hunks: [],
    oursProvenance: ['ours'], theirsProvenance: ['theirs'] },
}
const plan: RebasePlan = {
  upstreamOid: 'base', headOid: 'head', steps: [
    { action: 'pick', commitOid: 'one', message: null },
    { action: 'squash', commitOid: 'two', message: null },
    { action: 'drop', commitOid: 'three', message: null },
    { action: 'fixup', commitOid: 'four', message: null },
  ],
}
const paused: RebaseExecution = {
  sequencerHeadOid: 'replayed-head', appliedStepCount: 3,
  pause: { sequencerPath: '/retained-sequencer', editCommitOid: 'paused-commit', nextStepIndex: 4 },
}

function panel(execution: RebaseExecution | null = null) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: path, loadState: 'ready' })
  const store = useRebaseStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const session = store.sessionFor(path)
  session.plan = structuredClone(plan)
  session.execution = execution
  const wrapper = mount(GcRebasePanel, { global: { plugins: [pinia], stubs: { teleport: true } } })
  return { wrapper, store, session, repository, tasks }
}

describe('GcRebasePanel', () => {
  it('tracks one recovery discovery task through settlement without an inline progress note', async () => {
    let finish!: (value: unknown) => void
    commands.listRebaseRecoveries.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const { wrapper, tasks } = panel()
    const discovery = tasks.tasks.filter(task => task.subject === REBASE_COPY.discovering)
    expect(discovery).toHaveLength(1)
    expect(wrapper.text()).not.toContain(REBASE_COPY.discovering)
    const settle = vi.spyOn(tasks, 'settle')

    finish({ status: 'ok', data: { entries: [] } })
    await flushPromises()

    expect(settle).toHaveBeenCalledWith(discovery[0]!.id)
    expect(tasks.tasks.some(task => task.id === discovery[0]!.id)).toBe(false)
    expect(wrapper.text()).not.toContain(REBASE_COPY.discovering)
  })

  it('tracks one rebase operation task through settlement without an inline progress note', async () => {
    const { wrapper, session, tasks } = panel()
    await flushPromises()
    let finish!: (value: unknown) => void
    commands.buildRebasePlan.mockReturnValue(new Promise(resolve => { finish = resolve }))
    session.upstreamOid = 'base'
    session.headOid = 'head'
    await nextTick()
    const settle = vi.spyOn(tasks, 'settle')

    await wrapper.get('fieldset button').trigger('click')
    const operation = tasks.tasks.filter(task => task.subject === REBASE_COPY.busy)
    expect(operation).toHaveLength(1)
    expect(wrapper.text()).not.toContain(REBASE_COPY.busy)

    finish({ status: 'ok', data: plan })
    await flushPromises()

    expect(settle).toHaveBeenCalledWith(operation[0]!.id)
    expect(tasks.tasks.some(task => task.id === operation[0]!.id)).toBe(false)
    expect(wrapper.text()).not.toContain(REBASE_COPY.busy)
  })

  it('opens the existing conflict resolver on the retained sequencer and keeps abort available', async () => {
    const recovery = { plan, execution: paused, phase: 'conflict', canContinue: true, canAbort: true, detail: 'Resolve files' }
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: recovery }] } })
    commands.getMergeConflicts.mockImplementation(async (repoPath: string) => ({
      status: 'ok', data: repoPath === paused.pause?.sequencerPath ? [rebaseConflict] : [],
    }))
    const { wrapper } = panel(paused)
    await flushPromises()
    const resolvers = wrapper.findAllComponents(GcConflictResolutionPanel)
    expect(resolvers.length).toBeGreaterThan(0)
    expect(resolvers).toHaveLength(1)
    expect(resolvers[0]!.props('repoPath')).toBe(paused.pause!.sequencerPath)
    expect(commands.getMergeConflicts).toHaveBeenCalledWith(paused.pause!.sequencerPath)
    expect(wrapper.find('[data-merged-editor]').exists()).toBe(true)
    expect(wrapper.find('[data-rebase-abort]').exists()).toBe(true)
  })
  it('shows a corrupt recovery beside a usable pause without offering actions on the corrupt entry', async () => {
    const recovery = { plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready' }
    const unavailable = { registrationPath: '/repo/.git/ngg-rebase-recoveries/corrupt.json', sequencerPath: '/corrupt-sequencer', reason: 'sessionUnreadable', detail: 'Retained session contains invalid JSON' }
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [
      { kind: 'unavailable', value: unavailable }, { kind: 'available', value: recovery },
    ] } })
    const { wrapper, session } = panel()
    await flushPromises()
    expect(session.recoveryState).toBe('ready')
    expect(session.recoveryError).toBeNull()
    expect(session.recoveries).toEqual([recovery])
    expect(session.unavailableRecoveries).toEqual([unavailable])
    expect(wrapper.findAll('[data-rebase-recovery]')).toHaveLength(1)
    expect(wrapper.findAll('[data-rebase-recovery-unavailable]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === REBASE_RECOVERY_UNAVAILABLE_REASONS.sessionUnreadable
      && item.detail === unavailable.detail)).toBe(true)
    expect(session.recovery).toBeNull()
    expect(wrapper.find('[data-rebase-abort]').exists()).toBe(false)
    await wrapper.get('[data-rebase-recovery] button').trigger('click')
    expect(session.recovery).toEqual(recovery)
    expect(session.execution).toEqual(paused)
    expect(wrapper.find('[data-rebase-abort]').exists()).toBe(true)
    expect(wrapper.text()).not.toContain(REBASE_COPY.noRecoveries)
  })

  it('renders distinct malformed registration identities and retries without mutation controls', async () => {
    const entries = ['first.json', 'second.json'].map(name => ({ kind: 'unavailable', value: {
      registrationPath: `/repo/.git/ngg-rebase-recoveries/${name}`, sequencerPath: '', reason: 'registrationInvalid', detail: 'Malformed registration',
    } }))
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries } })
    const { wrapper } = panel()
    await flushPromises()
    expect(entries).toHaveLength(2)
    expect(wrapper.findAll('[data-rebase-recovery-unavailable]')).toHaveLength(0)
    const messages = useMessagesStore().items.filter(item => item.text === REBASE_RECOVERY_UNAVAILABLE_REASONS.registrationInvalid)
    expect(messages).toHaveLength(entries.length)
    for (const [index, message] of messages.entries()) {
      expect(message.key).toContain(entries[index]!.value.registrationPath)
      expect(message.detail).toBe(entries[index]!.value.detail)
    }
    expect(wrapper.find('[data-rebase-abort]').exists()).toBe(false)
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [] } })
    await wrapper.get('[data-rebase-recoveries-refresh]').trigger('click')
    await flushPromises()
    expect(commands.listRebaseRecoveries).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('[data-rebase-recovery-unavailable]')).toHaveLength(0)
  })

  it('discovers a retained pause, confirms abort explicitly, and displays retained state without rollback claims', async () => {
    const recovery = { plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Retained edit checkpoint' }
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: recovery }] } })
    const { wrapper } = panel(paused)
    await flushPromises()
    expect(commands.listRebaseRecoveries).toHaveBeenCalledWith(path)
    await wrapper.get('[data-rebase-abort]').trigger('click')
    expect(commands.abortRebase).not.toHaveBeenCalled()
    expect(wrapper.get('[role="alertdialog"]').text()).not.toContain(REBASE_COPY.abortWarning)
    expect(useMessagesStore().items.some(item => item.text === REBASE_COPY.abortWarning)).toBe(true)
    const aborted = { ...recovery, phase: 'aborted', canContinue: false, canAbort: false, detail: 'Edits retained' }
    commands.abortRebase.mockResolvedValue({ status: 'ok', data: aborted })
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: aborted }] } })
    await wrapper.get('[data-rebase-abort-confirm]').trigger('click')
    await flushPromises()
    expect(commands.abortRebase).toHaveBeenCalledWith(path, paused.pause)
    expect(wrapper.get('[role="status"]').text()).toContain(REBASE_COPY.aborted)
    expect(wrapper.get('[role="status"]').text()).not.toContain(REBASE_COPY.continue)
    expect(wrapper.get('[role="status"]').text()).not.toContain(REBASE_COPY.completed)
    expect(wrapper.text()).toContain(paused.pause!.sequencerPath)
  })

  it('offers inspection but no abort for publication recovery', async () => {
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: { plan, execution: paused,
      phase: 'publishing', canContinue: true, canAbort: false, detail: 'Publication may have started' } }] } })
    const { wrapper } = panel(paused)
    await flushPromises()
    expect(wrapper.findAll('[data-rebase-recovery]')).toHaveLength(1)
    expect(wrapper.find('[data-rebase-abort]').exists()).toBe(false)
    expect(wrapper.text()).toContain('Publication may have started')
  })

  it('renders a distinct paused state with the received commit and next step index', () => {
    const { wrapper } = panel(paused)
    const status = wrapper.get('[role="status"]')
    expect(status.text()).toContain(REBASE_COPY.paused)
    expect(status.text()).toContain('paused-commit')
    expect(status.text()).toContain('/retained-sequencer')
    expect(status.text()).toContain(REBASE_COPY.next)
    expect(status.findAll('dd')).toHaveLength(5)
    expect(status.findAll('dd').map((entry) => entry.text())).toEqual([
      'replayed-head', '3', 'paused-commit', '4', '/retained-sequencer',
    ])
    expect(status.text()).toContain(REBASE_COPY.continue)
    expect(wrapper.text()).not.toContain(REBASE_COPY.completed)
  })

  it('renders completion when execution has no pause', () => {
    const { wrapper } = panel({ ...paused, pause: null })
    const status = wrapper.get('[role="status"]')
    expect(status.text()).toContain(REBASE_COPY.completed)
    expect(status.text()).toContain('replayed-head')
    expect(status.text()).not.toContain(REBASE_COPY.continue)
    expect(status.text()).not.toContain(REBASE_COPY.paused)
  })

  it('offers all six actions and updates the store from the selector', async () => {
    const { wrapper, session } = panel()
    const select = wrapper.get('select')
    const options = select.findAll('option')
    expect(options).toHaveLength(6)
    expect(options.map((option) => option.attributes('value'))).toEqual(REBASE_ACTIONS)
    await select.setValue('reword')
    await wrapper.get('textarea').setValue('New message')
    expect(session.plan?.steps[0]).toEqual({ action: 'reword', commitOid: 'one', message: 'New message' })
    await select.setValue('pick')
    expect(session.plan?.steps[0].message).toBeNull()
  })

  it('reorders the visible steps using the keyboard-accessible move control', async () => {
    const { wrapper, session } = panel()
    expect(wrapper.findAllComponents(GcRebaseStep)).toHaveLength(4)
    await wrapper.getComponent(GcRebaseStep).findAll('button')[1].trigger('click')
    const rows = wrapper.findAll('[data-rebase-commit]')
    expect(rows).toHaveLength(4)
    expect(rows.map((row) => row.attributes('data-rebase-commit'))).toEqual(['two', 'one', 'three', 'four'])
    expect(session.plan?.steps[0].commitOid).toBe('two')
    expect(wrapper.text()).toContain(REBASE_COPY.missingGroup)
  })

  it('paginates large rebase plans and renders only the current page', async () => {
    const { wrapper, session } = panel()
    const stepCount = REBASE_STEP_PAGE_SIZE + 7
    const largePlan: RebasePlan = {
      ...plan,
      steps: Array.from({ length: stepCount }, (_, index) => ({
        action: 'pick' as const, commitOid: `commit-${index}`, message: null,
      })),
    }
    session.plan = largePlan
    await nextTick()

    expect(largePlan.steps.length).toBeGreaterThan(REBASE_STEP_PAGE_SIZE)
    expect(wrapper.findAllComponents(GcRebaseStep)).toHaveLength(REBASE_STEP_PAGE_SIZE)
    expect(wrapper.findAll('[data-rebase-commit]')[0]?.attributes('data-rebase-commit')).toBe('commit-0')

    await wrapper.get('[data-rebase-steps-next]').trigger('click')

    const visibleSteps = wrapper.findAllComponents(GcRebaseStep)
    expect(visibleSteps).toHaveLength(7)
    expect(wrapper.findAll('[data-rebase-commit]')[0]?.attributes('data-rebase-commit')).toBe(`commit-${REBASE_STEP_PAGE_SIZE}`)
  })

  it('shows squash and fixup grouping across dropped commits', () => {
    const { wrapper } = panel()
    const groups = wrapper.findAll('[data-rebase-group]')
    expect(groups).toHaveLength(2)
    for (const group of groups) expect(group.text()).toBe(`${REBASE_COPY.group} one`)
    expect(wrapper.text()).toContain(REBASE_COPY.dropped)
  })

  it('renders typed continuation errors while preserving the pause across repository switches', async () => {
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [{ kind: 'available', value: {
      plan, execution: paused, phase: 'edit', canContinue: true, canAbort: true, detail: 'Ready',
    } }] } })
    const { wrapper, store, repository } = panel(paused)
    await flushPromises()
    commands.continueRebasePlan.mockResolvedValue({
      status: 'error', error: { code: 'rebase', message: 'Resolve retained conflicts' },
    })
    await wrapper.get('[role="status"] button').trigger('click')
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text.includes('Resolve retained conflicts'))).toBe(true))
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    const failures = useMessagesStore().items.filter(item => item.failure?.code === 'rebase')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(commands.continueRebasePlan).toHaveBeenCalledWith(path, paused.pause)
    repository.repoPath = '/another'
    await nextTick()
    expect(wrapper.text()).not.toContain(REBASE_COPY.paused)
    repository.repoPath = path
    await nextTick()
    expect(wrapper.text()).toContain(REBASE_COPY.paused)
    expect(store.sessionFor(path).execution).toEqual(paused)
  })

  it('explains a merge in the rebase range instead of showing the raw error code', async () => {
    const mergeMessage = 'rebase range contains merge commit abc123, which cannot be replayed'
    commands.buildRebasePlan.mockResolvedValue({
      status: 'error', error: { code: REBASE_RANGE_CONTAINS_MERGE_CODE, message: mergeMessage },
    })
    const { wrapper, session, store } = panel()
    await flushPromises()
    session.upstreamOid = 'base'
    session.headOid = 'head'
    await store.buildPlan(path)
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(mergeMessage)
    expect(useMessagesStore().items.some(item => item.text.includes(mergeMessage))).toBe(true)
  })

  it('disables plan preparation and execution until recovery discovery settles', async () => {
    let settle: (value: unknown) => void = () => {}
    commands.listRebaseRecoveries.mockReturnValue(new Promise((resolve) => { settle = resolve }))
    const { wrapper, session } = panel()
    session.upstreamOid = 'base'
    session.headOid = 'head'
    await nextTick()
    expect(session.recoveryState).toBe('loading')
    const labels: string[] = [REBASE_COPY.build, REBASE_COPY.execute]
    const controls = wrapper.findAll('button').filter(button => labels.includes(button.text()))
    expect(controls).toHaveLength(2)
    for (const control of controls) expect(control.attributes('disabled')).toBeDefined()
    await controls[1]!.trigger('click')
    expect(commands.parseRebasePlan).not.toHaveBeenCalled()
    settle({ status: 'ok', data: { entries: [] } })
    await flushPromises()
    expect(session.recoveryState).toBe('ready')
    for (const control of controls) expect(control.attributes('disabled')).toBeUndefined()
  })
})
