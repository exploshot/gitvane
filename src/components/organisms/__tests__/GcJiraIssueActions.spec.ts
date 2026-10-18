import { createPinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcJiraIssueActions from '@/components/organisms/GcJiraIssueActions.vue'
import { useJiraIssueActionsStore } from '@/stores/jiraIssueActions'
import { useMessagesStore } from '@/stores/messages'

const ipc = vi.hoisted(() => ({
  getJiraTransitions: vi.fn(), transitionJiraIssue: vi.fn(),
  commentOnJiraIssue: vi.fn(), linkJiraPullRequest: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc }))
enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia()); vi.resetAllMocks()
  ipc.getJiraTransitions.mockResolvedValue({ status: 'ok', data: [{ id: '31', name: 'In Progress' }] })
  ipc.transitionJiraIssue.mockResolvedValue({ status: 'ok', data: null })
  ipc.commentOnJiraIssue.mockResolvedValue({ status: 'ok', data: null })
  ipc.linkJiraPullRequest.mockResolvedValue({ status: 'ok', data: null })
})

it('writes only after an explicit Jira action', async () => {
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  await flushPromises()
  expect(ipc.transitionJiraIssue).not.toHaveBeenCalled()
  expect(ipc.commentOnJiraIssue).not.toHaveBeenCalled()
  expect(ipc.linkJiraPullRequest).not.toHaveBeenCalled()
  await wrapper.findAll('button').find(button => button.text() === 'Load transitions')!.trigger('click')
  await flushPromises()
  expect(ipc.getJiraTransitions).toHaveBeenCalledWith('/repo', 'jira-cloud', 'PROJ-123')
  await wrapper.findAll('button').find(button => button.text() === 'Transition issue')!.trigger('click')
  await flushPromises()
  expect(ipc.transitionJiraIssue).toHaveBeenCalledWith('/repo', 'jira-cloud', 'PROJ-123', '31')
})

it('discards transitions from the previously selected issue', async () => {
  const transitionForA = { id: '31', name: 'In Progress' }
  const transitionForB = { id: '41', name: 'Done' }
  let resolveFirst!: (result: { status: 'ok'; data: (typeof transitionForA)[] }) => void
  ipc.getJiraTransitions
    .mockReturnValueOnce(new Promise(resolve => { resolveFirst = resolve }))
    .mockResolvedValueOnce({ status: 'ok', data: [transitionForB] })
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  await wrapper.findAll('button').find(button => button.text() === 'Load transitions')!.trigger('click')
  await wrapper.setProps({ issueId: 'PROJ-124' })
  resolveFirst({ status: 'ok', data: [transitionForA] })
  await flushPromises()
  expect(wrapper.findAll('option')).toHaveLength(0)
  expect(ipc.transitionJiraIssue).not.toHaveBeenCalled()
  await wrapper.findAll('button').find(button => button.text() === 'Load transitions')!.trigger('click')
  await flushPromises()
  expect(wrapper.findAll('option').map(option => option.attributes('value'))).toEqual([transitionForB.id])
  await wrapper.findAll('button').find(button => button.text() === 'Transition issue')!.trigger('click')
  await flushPromises()
  expect(ipc.transitionJiraIssue).toHaveBeenCalledWith('/repo', 'jira-cloud', 'PROJ-124', transitionForB.id)
})

it('submits a comment only after the add comment button is clicked', async () => {
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  await wrapper.get('textarea').setValue('  Please review  ')
  await flushPromises()
  expect(ipc.commentOnJiraIssue).not.toHaveBeenCalled()
  await wrapper.findAll('button').find(button => button.text() === 'Add comment')!.trigger('click')
  await flushPromises()
  expect(ipc.commentOnJiraIssue).toHaveBeenCalledTimes(1)
  expect(ipc.commentOnJiraIssue).toHaveBeenCalledWith('/repo', 'jira-cloud', 'PROJ-123', 'Please review')
  expect(wrapper.emitted('updated')).toHaveLength(1)
})

it('links a pull request only after the link button is clicked', async () => {
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  const inputs = wrapper.findAll('input')
  expect(inputs).toHaveLength(2)
  await inputs[0]!.setValue('  https://github.com/example/repo/pull/1  ')
  await inputs[1]!.setValue('  Review PR  ')
  await flushPromises()
  expect(ipc.linkJiraPullRequest).not.toHaveBeenCalled()
  await wrapper.findAll('button').find(button => button.text() === 'Link pull request')!.trigger('click')
  await flushPromises()
  expect(ipc.linkJiraPullRequest).toHaveBeenCalledTimes(1)
  expect(ipc.linkJiraPullRequest).toHaveBeenCalledWith(
    '/repo', 'jira-cloud', 'PROJ-123', 'https://github.com/example/repo/pull/1', 'Review PR',
  )
  expect(wrapper.emitted('updated')).toHaveLength(1)
})

it('reports a Jira write failure through the message centre', async () => {
  ipc.commentOnJiraIssue.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Denied' } })
  const write = vi.spyOn(useJiraIssueActionsStore(), 'write')
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  await wrapper.get('textarea').setValue('Please review')
  await wrapper.findAll('button').find(button => button.text() === 'Add comment')!.trigger('click')
  await flushPromises()
  const messages = useMessagesStore().items
  expect(write).toHaveBeenCalledOnce()
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'error', detail: 'Denied', count: 1 })
  expect(wrapper.text()).not.toContain('Denied')
})

it('reports a Jira transition-load failure once', async () => {
  ipc.getJiraTransitions.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Denied' } })
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  await wrapper.findAll('button').find(button => button.text() === 'Load transitions')!.trigger('click')
  await flushPromises()
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'error', detail: 'Denied', count: 1 })
})

it('reports a rejected Jira write once', async () => {
  ipc.commentOnJiraIssue.mockRejectedValue(new Error('Denied'))
  const wrapper = mount(GcJiraIssueActions, { props: {
    repoPath: '/repo', connectionId: 'jira-cloud', issueId: 'PROJ-123',
  } })
  await wrapper.get('textarea').setValue('Please review')
  await wrapper.findAll('button').find(button => button.text() === 'Add comment')!.trigger('click')
  await flushPromises()
  const messages = useMessagesStore().items
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ severity: 'error', detail: 'Error: Denied', count: 1 })
})
