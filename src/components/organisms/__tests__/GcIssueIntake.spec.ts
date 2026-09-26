import { createPinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIssueIntake from '@/components/organisms/GcIssueIntake.vue'
import { ISSUE_INTAKE_COPY as copy } from '@/constants/issueTracker'
import { useIssueTrackerStore } from '@/stores/issueTracker'

const ipc = vi.hoisted(() => ({ listAssignedIssueTrackerIssues: vi.fn(), openIssueTrackerIssue: vi.fn() }))
const branch = vi.hoisted(() => ({ createBranch: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc }))
vi.mock('@/composables/useRepositoryCommands', () => ({ useRepositoryCommands: () => branch }))
enableAutoUnmount(afterEach)
const issue = { connectionId: 'work', issueId: 'NGG-132', summary: '<script>alert(1)</script>',
  project: { key: 'NGG', name: 'Project', icon: null }, issueType: null, state: null, priority: null,
  assignees: [], dueDateMillis: null, resolvedAtMillis: null }
beforeEach(() => {
  setActivePinia(createPinia()); vi.resetAllMocks()
  const tracker = useIssueTrackerStore()
  tracker.repoPath = '/one'
  tracker.bindings = [{ repositoryPath: '/one', connectionId: 'work', prefixes: ['NGG'] }]
  ipc.listAssignedIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [issue], nextOffset: 20, fetchedAtMillis: 1 } })
  ipc.openIssueTrackerIssue.mockResolvedValue({ status: 'ok', data: null })
  branch.createBranch.mockResolvedValue(true)
})
it('pages within the repository mapping and uses scoped actions without rendering issue markup', async () => {
  const wrapper = mount(GcIssueIntake); await flushPromises()
  expect(ipc.listAssignedIssueTrackerIssues).toHaveBeenCalledWith('/one', 'work', 'NGG', 0)
  expect(wrapper.find('script').exists()).toBe(false)
  expect(wrapper.text()).toContain(issue.summary)
  await wrapper.get('.pages button:last-child').trigger('click'); await flushPromises()
  expect(ipc.listAssignedIssueTrackerIssues).toHaveBeenLastCalledWith('/one', 'work', 'NGG', 20)
  await wrapper.get('li button:first-child').trigger('click')
  expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith('/one', 'work', 'NGG-132')
  await wrapper.get('li button:nth-child(2)').trigger('click')
  expect(branch.createBranch).toHaveBeenCalledWith('issue/NGG-132', 'HEAD')
  expect(wrapper.get('li button:nth-child(3)').attributes('disabled')).toBeDefined()
  expect(wrapper.text()).toContain(copy.dispatchUnavailable)
})
it('shows stale and denied states and discards an old repository reply', async () => {
  ipc.listAssignedIssueTrackerIssues.mockResolvedValueOnce({ status: 'ok', data: {
    kind: 'stale', issues: [issue], nextOffset: null, fetchedAtMillis: 1, reason: 'network',
  } })
  const wrapper = mount(GcIssueIntake); await flushPromises()
  expect(wrapper.text()).toContain(copy.stale)
  ipc.listAssignedIssueTrackerIssues.mockResolvedValueOnce({ status: 'ok', data: { kind: 'unavailable', reason: 'permissionDenied' } })
  await wrapper.get('button').trigger('click'); await flushPromises()
  expect(wrapper.text()).toContain(copy.permissionDenied)
  expect(wrapper.findAll('li')).toHaveLength(0)
  let finish!: (value: unknown) => void
  ipc.listAssignedIssueTrackerIssues.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  await wrapper.get('button').trigger('click')
  const tracker = useIssueTrackerStore()
  tracker.repoPath = '/two'
  tracker.bindings = []
  await flushPromises()
  finish({ status: 'ok', data: { kind: 'fresh', issues: [issue], nextOffset: null, fetchedAtMillis: 1 } })
  await flushPromises()
  expect(wrapper.text()).toContain(copy.missingMapping)
  expect(wrapper.findAll('li')).toHaveLength(0)
})
it('settles loading when a repository switch removes the issue mapping', async () => {
  let finish!: (value: unknown) => void
  ipc.listAssignedIssueTrackerIssues.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const wrapper = mount(GcIssueIntake)
  expect(wrapper.get('[role="status"]').text()).toBe(copy.loading)

  const tracker = useIssueTrackerStore()
  tracker.repoPath = '/two'
  tracker.bindings = []
  await flushPromises()

  expect(wrapper.text()).toContain(copy.missingMapping)
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  finish({ status: 'ok', data: { kind: 'fresh', issues: [issue], nextOffset: null, fetchedAtMillis: 1 } })
  await flushPromises()
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  expect(wrapper.findAll('li')).toHaveLength(0)
})

it('shows the assigned-issues IPC error code and message and clears it on refresh', async () => {
  const error = { code: 'validation', message: 'Invalid assigned-issues project key' }
  ipc.listAssignedIssueTrackerIssues.mockResolvedValueOnce({ status: 'error', error })
  const wrapper = mount(GcIssueIntake); await flushPromises()
  expect(wrapper.get('[role="alert"]').text()).toContain(error.code)
  expect(wrapper.get('[role="alert"]').text()).toContain(error.message)
  expect(wrapper.text()).not.toContain(copy.connectionUnavailable)
  await wrapper.get('button').trigger('click'); await flushPromises()
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  expect(wrapper.text()).toContain(issue.summary)
})
