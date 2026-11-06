import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcProgrammeApprovalControl from '@/components/organisms/GcProgrammeApprovalControl.vue'
import { PROGRAMME_COPY } from '@/constants/programme'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useProgrammeStore } from '@/stores/programme'
import { programmeSnapshot } from '@/tests/support/programmeFixtures'

const api = vi.hoisted(() => ({
  approveProgrammePr: vi.fn(), queuedProgrammeBuilds: vi.fn(), startProgrammeBuild: vi.fn(),
  listProgrammes: vi.fn(), showProgramme: vi.fn(), programmeApprovalStates: vi.fn(),
}))

vi.mock('@/api/ipcCommands', () => ({ commands: {} }))
vi.mock('@/api/programme', async importOriginal => ({
  ...await importOriginal<typeof import('@/api/programme')>(), ...api,
}))

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  const snapshot = programmeSnapshot()
  api.listProgrammes.mockResolvedValue([snapshot.programme])
  api.showProgramme.mockResolvedValue(snapshot)
  api.programmeApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'changed' }])
  api.queuedProgrammeBuilds.mockResolvedValue([])
})

async function openControl(wrapper: ReturnType<typeof mount>) {
  const details = wrapper.element as HTMLDetailsElement
  details.open = true
  await wrapper.trigger('toggle')
  await flushPromises()
}

async function openApproval(repositoryPath: string | null = '/repo') {
  useProgrammeStore().selectedId = 'programme-1'
  const wrapper = mount(GcProgrammeApprovalControl, { props: { repositoryPath } })
  expect(api.showProgramme).not.toHaveBeenCalled()
  await openControl(wrapper)
  expect(api.showProgramme).toHaveBeenCalledWith('programme-1')
  await wrapper.get('[data-ui="programme.pr"]').setValue('pr-2')
  expect((wrapper.get('[data-ui="programme.target"]').element as HTMLInputElement).value).toBe('refs/heads/GV-2')
  return wrapper
}

it('shows authoritative decisions, notes and Changed before requiring confirmation', async () => {
  const snapshot = programmeSnapshot()
  expect(snapshot.questions).toHaveLength(1)
  snapshot.questions.push({ ...snapshot.questions[0]!, id: 'programme-question', prId: null,
    prompt: 'Programme context outside this approval' })
  api.showProgramme.mockResolvedValue(snapshot)
  const wrapper = await openApproval()
  const summary = wrapper.get('[data-ui="programme.summary"]')
  expect(summary.findAll('dt')).toHaveLength(3)
  expect(summary.text()).toContain('Which migration?')
  expect(summary.text()).toContain('Preserve settings')
  expect(summary.text()).toContain('Keep older projects working')
  expect(summary.text()).toContain('Preserve existing settings')
  expect(summary.text()).toContain('Settings migration passes')
  expect(summary.text()).not.toContain('Programme context outside this approval')
  expect(summary.text()).toContain(PROGRAMME_COPY.approvalStates.changed)
  expect(summary.text()).toContain('b'.repeat(64))
  expect(wrapper.findAll('select')).toHaveLength(1)
  expect(wrapper.find('[data-ui="programme.select"]').exists()).toBe(false)
  expect(wrapper.findAll('input:not([type="checkbox"])')).toHaveLength(1)
  expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeDefined()
  await wrapper.get('[data-ui="programme.confirm"]').setValue(true)
  expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeUndefined()
})

it('approves the displayed snapshot revision and hash after confirmation', async () => {
  const wrapper = await openApproval()
  api.approveProgrammePr.mockResolvedValue({ approval: { prId: 'pr-2' }, programmeRevision: 2,
    buildState: { kind: 'ready' } })
  api.programmeApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'approved' }])
  await wrapper.get('[data-ui="programme.confirm"]').setValue(true)
  await wrapper.get('[data-ui="programme.approve"]').trigger('click')
  await flushPromises()
  expect(api.approveProgrammePr).toHaveBeenCalledTimes(1)
  expect(api.approveProgrammePr).toHaveBeenCalledWith('programme-1', 'GV-2', 1, 'b'.repeat(64))
  expect(api.programmeApprovalStates).toHaveBeenCalledTimes(2)
  expect(wrapper.get('[data-ui="programme.summary"]').text()).toContain(PROGRAMME_COPY.approvalStates.approved)
  expect(wrapper.find('[data-ui="programme.confirm"]').exists()).toBe(false)
})

it('requires confirmation again after a refresh changes the displayed content', async () => {
  const wrapper = await openApproval()
  await wrapper.get('[data-ui="programme.confirm"]').setValue(true)
  const changed = programmeSnapshot()
  expect(changed.prs).toHaveLength(1)
  changed.prs[0]!.contentHash = 'd'.repeat(64)
  changed.programme.revision = 2
  api.showProgramme.mockResolvedValue(changed)
  await wrapper.get('[data-ui="programme.refresh"]').trigger('click')
  await flushPromises()
  expect(wrapper.get('[data-ui="programme.summary"]').text()).toContain('d'.repeat(64))
  expect((wrapper.get('[data-ui="programme.confirm"]').element as HTMLInputElement).checked).toBe(false)
  expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeDefined()
  expect(api.approveProgrammePr).not.toHaveBeenCalled()
})

it('presents a missing repository as unavailable and prevents approval and build', async () => {
  const wrapper = await openApproval(null)
  expect(wrapper.findAll('[data-repository-unavailable]')).toHaveLength(1)
  expect(wrapper.get('[data-ui="programme.confirm"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="programme.approve"]').attributes('disabled')).toBeDefined()
  expect(wrapper.get('[data-ui="programme.start"]').attributes('disabled')).toBeDefined()
  expect(api.approveProgrammePr).not.toHaveBeenCalled()
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()
})

it('restores a CLI-approved queued build when selecting its programme', async () => {
  api.programmeApprovalStates.mockResolvedValue([{ prId: 'pr-2', state: 'approved' }])
  api.queuedProgrammeBuilds.mockResolvedValue([{
    prId: 'pr-2', buildState: { kind: 'queued', waitingOnPrIds: ['pr-1'], waitingOnChecks: false },
  }])

  const wrapper = await openApproval()
  const background = useBackgroundTasksStore()
  expect(api.queuedProgrammeBuilds).toHaveBeenCalledTimes(1)
  expect(api.queuedProgrammeBuilds).toHaveBeenCalledWith('programme-1')
  expect(background.tasks).toHaveLength(1)
  expect(background.tasks[0]).toMatchObject({ phase: 'queued', kind: 'flows',
    identityKey: JSON.stringify(['programme-1', 'pr-2']) })
  expect(wrapper.get('[data-ui="programme.summary"]').text()).toContain(PROGRAMME_COPY.approvalStates.approved)
  expect(api.startProgrammeBuild).not.toHaveBeenCalled()
})

it('follows the programme selected in the header and drops the chosen PR when it changes', async () => {
  const store = useProgrammeStore()
  const wrapper = await openApproval()
  expect(wrapper.find('[data-ui="programme.summary"]').exists()).toBe(true)
  const other = programmeSnapshot()
  other.programme.id = 'programme-2'
  api.showProgramme.mockResolvedValue(other)
  store.selectedId = 'programme-2'
  await flushPromises()
  expect(api.showProgramme).toHaveBeenCalledTimes(2)
  expect(api.showProgramme).toHaveBeenLastCalledWith('programme-2')
  expect((wrapper.get('[data-ui="programme.pr"]').element as HTMLSelectElement).value).toBe('')
  expect(wrapper.find('[data-ui="programme.summary"]').exists()).toBe(false)
})

it('loads nothing while no programme is selected', async () => {
  const wrapper = mount(GcProgrammeApprovalControl, { props: { repositoryPath: '/repo' } })
  await openControl(wrapper)
  expect(useProgrammeStore().selectedId).toBeNull()
  expect(api.showProgramme).not.toHaveBeenCalled()
  expect(api.listProgrammes).not.toHaveBeenCalled()
  expect(wrapper.get('[data-ui="programme.pr"]').attributes('disabled')).toBeDefined()
})
