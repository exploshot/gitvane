import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcMultiplanApprovalControl from '@/components/organisms/GcMultiplanApprovalControl.vue'
import { MULTIPLAN_COPY } from '@/constants/multiplan'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMultiplanStore } from '@/stores/multiplan'
import { multiplanAnalysis, multiplanSnapshot } from '@/tests/support/multiplanFixtures'

const api = vi.hoisted(() => ({
  approveMultiplanPr: vi.fn(), queuedMultiplanBuilds: vi.fn(), startMultiplanBuild: vi.fn(),
  showMultiplan: vi.fn(), multiplanApprovalStates: vi.fn(),
}))

vi.mock('@/api/ipcCommands', () => ({ commands: {} }))
vi.mock('@/api/multiplan', async importOriginal => ({
  ...await importOriginal<typeof import('@/api/multiplan')>(), ...api,
}))

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  const snapshot = multiplanSnapshot()
  api.showMultiplan.mockResolvedValue(snapshot)
  api.multiplanApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'changed' }])
  api.queuedMultiplanBuilds.mockResolvedValue([])
})

async function openControl(wrapper: ReturnType<typeof mount>) {
  const details = wrapper.element as HTMLDetailsElement
  details.open = true
  await wrapper.trigger('toggle')
  await flushPromises()
}

async function openApproval(repositoryPath: string | null = '/repo') {
  useMultiplanStore().selectedId = 'multiplan-1'
  const wrapper = mount(GcMultiplanApprovalControl, { props: { repositoryPath } })
  expect(api.showMultiplan).not.toHaveBeenCalled()
  await openControl(wrapper)
  expect(api.showMultiplan).toHaveBeenCalledWith('multiplan-1')
  await wrapper.get('[data-ui="multiplan.pr"]').setValue('pr-2')
  expect((wrapper.get('[data-ui="multiplan.target"]').element as HTMLInputElement).value).toBe('refs/heads/GV-2')
  return wrapper
}

it('shows authoritative decisions, notes and Changed before requiring confirmation', async () => {
  const snapshot = multiplanSnapshot()
  expect(snapshot.questions).toHaveLength(1)
  snapshot.questions.push({ ...snapshot.questions[0]!, id: 'multiplan-question', prId: null,
    prompt: 'Multiplan context outside this approval' })
  api.showMultiplan.mockResolvedValue(snapshot)
  const wrapper = await openApproval()
  const summary = wrapper.get('[data-ui="multiplan.summary"]')
  expect(summary.findAll('dt')).toHaveLength(3)
  expect(summary.text()).toContain('Which migration?')
  expect(summary.text()).toContain('Preserve settings')
  expect(summary.text()).toContain('Keep older projects working')
  expect(summary.text()).toContain('Preserve existing settings')
  expect(summary.text()).toContain('Settings migration passes')
  expect(summary.text()).not.toContain('Multiplan context outside this approval')
  expect(summary.text()).toContain(MULTIPLAN_COPY.approvalStates.changed)
  expect(summary.text()).toContain('b'.repeat(64))
  expect(wrapper.findAll('select')).toHaveLength(1)
  expect(wrapper.find('[data-ui="multiplan.select"]').exists()).toBe(false)
  expect(wrapper.findAll('input:not([type="checkbox"])')).toHaveLength(1)
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeDefined()
  await wrapper.get('[data-ui="multiplan.confirm"]').setValue(true)
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeUndefined()
})

it('approves the displayed snapshot revision and hash after confirmation', async () => {
  const wrapper = await openApproval()
  api.approveMultiplanPr.mockResolvedValue({ approval: { prId: 'pr-2' }, multiplanRevision: 2,
    buildState: { kind: 'ready' } })
  api.multiplanApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'approved' }])
  await wrapper.get('[data-ui="multiplan.confirm"]').setValue(true)
  await wrapper.get('[data-ui="multiplan.approve"]').trigger('click')
  await flushPromises()
  expect(api.approveMultiplanPr).toHaveBeenCalledTimes(1)
  expect(api.approveMultiplanPr).toHaveBeenCalledWith('multiplan-1', 'GV-2', 1, 'b'.repeat(64))
  expect(api.multiplanApprovalStates).toHaveBeenCalledTimes(2)
  expect(wrapper.get('[data-ui="multiplan.summary"]').text()).toContain(MULTIPLAN_COPY.approvalStates.approved)
  expect(wrapper.find('[data-ui="multiplan.confirm"]').exists()).toBe(false)
})

it('requires confirmation again after a refresh changes the displayed content', async () => {
  const wrapper = await openApproval()
  await wrapper.get('[data-ui="multiplan.confirm"]').setValue(true)
  const changed = multiplanSnapshot()
  expect(changed.prs).toHaveLength(1)
  changed.prs[0]!.contentHash = 'd'.repeat(64)
  changed.multiplan.revision = 2
  api.showMultiplan.mockResolvedValue(changed)
  await wrapper.get('[data-ui="multiplan.refresh"]').trigger('click')
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.summary"]').text()).toContain('d'.repeat(64))
  expect((wrapper.get('[data-ui="multiplan.confirm"]').element as HTMLInputElement).checked).toBe(false)
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeDefined()
  expect(api.approveMultiplanPr).not.toHaveBeenCalled()
})

it('presents a missing repository as unavailable and prevents approval and build', async () => {
  const wrapper = await openApproval(null)
  expect(wrapper.findAll('[data-repository-unavailable]')).toHaveLength(1)
  expect(wrapper.get('[data-ui="multiplan.confirm"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="multiplan.start"]').attributes('disabled')).toBeDefined()
  expect(api.approveMultiplanPr).not.toHaveBeenCalled()
  expect(api.startMultiplanBuild).not.toHaveBeenCalled()
})

it('restores a CLI-approved queued build when selecting its multiplan', async () => {
  api.multiplanApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'approved' }])
  api.queuedMultiplanBuilds.mockResolvedValue([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }])

  const wrapper = await openApproval()
  const background = useBackgroundTasksStore()
  expect(api.queuedMultiplanBuilds).toHaveBeenCalledTimes(1)
  expect(api.queuedMultiplanBuilds).toHaveBeenCalledWith('multiplan-1')
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ phase: 'queued', kind: 'flows',
    identityKey: JSON.stringify(['multiplan-1', 'pr-2']) })
  expect(wrapper.get('[data-ui="multiplan.summary"]').text()).toContain(MULTIPLAN_COPY.approvalStates.approved)
  expect(api.startMultiplanBuild).not.toHaveBeenCalled()
})

it('follows the multiplan selected in the header and drops the chosen PR when it changes', async () => {
  const store = useMultiplanStore()
  const wrapper = await openApproval()
  expect(wrapper.find('[data-ui="multiplan.summary"]').exists()).toBe(true)
  const other = multiplanSnapshot()
  other.multiplan.id = 'multiplan-2'
  api.showMultiplan.mockResolvedValue(other)
  store.selectedId = 'multiplan-2'
  await flushPromises()
  expect(api.showMultiplan).toHaveBeenCalledTimes(2)
  expect(api.showMultiplan).toHaveBeenLastCalledWith('multiplan-2')
  expect((wrapper.get('[data-ui="multiplan.pr"]').element as HTMLSelectElement).value).toBe('')
  expect(wrapper.find('[data-ui="multiplan.summary"]').exists()).toBe(false)
})

it('loads nothing while no multiplan is selected', async () => {
  const wrapper = mount(GcMultiplanApprovalControl, { props: { repositoryPath: '/repo' } })
  await openControl(wrapper)
  expect(useMultiplanStore().selectedId).toBeNull()
  expect(api.showMultiplan).not.toHaveBeenCalled()
  expect(wrapper.get('[data-ui="multiplan.pr"]').attributes('disabled')).toBeDefined()
})

it('explains why approval is disabled until a PR is chosen and confirmed', async () => {
  const wrapper = mount(GcMultiplanApprovalControl, { props: { repositoryPath: '/repo' } })
  useMultiplanStore().selectedId = 'multiplan-1'
  await openControl(wrapper)
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('title')).toBe(MULTIPLAN_COPY.approveNeedsPr)
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveNeedsPr)
  await wrapper.get('[data-ui="multiplan.pr"]').setValue('pr-2')
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveNeedsConfirmation)
  await wrapper.get('[data-ui="multiplan.confirm"]').setValue(true)
  expect(wrapper.find('[data-ui="multiplan.approve-hint"]').exists()).toBe(false)
})

it('keeps approval available beside a blocking cycle because the cycle only blocks builds', async () => {
  const store = useMultiplanStore()
  const analysis = multiplanAnalysis()
  analysis.graph.blockingCycle = { edgeIds: ['edge-1'] }
  store.analysis = analysis
  store.selectedId = analysis.snapshot.multiplan.id
  const wrapper = mount(GcMultiplanApprovalControl, { props: { repositoryPath: '/repo' } })
  await openControl(wrapper)
  await wrapper.get('[data-ui="multiplan.pr"]').setValue('pr-2')
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveNeedsConfirmation)
  await wrapper.get('[data-ui="multiplan.confirm"]').setValue(true)
  expect(wrapper.find('[data-ui="multiplan.approve-hint"]').exists()).toBe(false)
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeUndefined()
})

it('names a merged PR as the reason approval is disabled even after confirmation', async () => {
  const snapshot = multiplanSnapshot()
  expect(snapshot.prs).toHaveLength(1)
  snapshot.prs[0]!.status = 'merged'
  api.showMultiplan.mockResolvedValue(snapshot)
  const wrapper = await openApproval()
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveMerged)
  await wrapper.get('[data-ui="multiplan.confirm"]').setValue(true)
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('title')).toBe(MULTIPLAN_COPY.approveMerged)
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveMerged)
})

it('names the snapshot load as the reason approval is disabled while it is in flight', async () => {
  let resolve!: (value: ReturnType<typeof multiplanSnapshot>) => void
  api.showMultiplan.mockReturnValue(new Promise(done => { resolve = done }))
  useMultiplanStore().selectedId = 'multiplan-1'
  const wrapper = mount(GcMultiplanApprovalControl, { props: { repositoryPath: '/repo' } })
  await openControl(wrapper)
  expect(wrapper.get('[data-ui="multiplan.approve"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveLoading)
  resolve(multiplanSnapshot())
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveNeedsPr)
})

it('reports an unavailable approval state once the snapshot load has failed', async () => {
  api.showMultiplan.mockRejectedValue(new Error('snapshot unavailable'))
  useMultiplanStore().selectedId = 'multiplan-1'
  const wrapper = mount(GcMultiplanApprovalControl, { props: { repositoryPath: '/repo' } })
  await openControl(wrapper)
  await flushPromises()
  expect(wrapper.get('[data-ui="multiplan.approve-hint"]').text()).toBe(MULTIPLAN_COPY.approveStateUnavailable)
})
