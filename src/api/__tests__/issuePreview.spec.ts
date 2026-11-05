import { afterEach, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { getIssueTrackerPreview } from '@/api/issuePreview'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

afterEach(() => { vi.resetAllMocks(); vi.unstubAllGlobals() })

it('sends one cancellation request for every aborted preview lookup', () => {
  const requestIds = ['preview-first', 'preview-second']
  const nextId = vi.fn()
    .mockReturnValueOnce(requestIds[0])
    .mockReturnValueOnce(requestIds[1])
  vi.stubGlobal('crypto', { randomUUID: nextId })
  vi.mocked(invoke).mockImplementation(() => new Promise<never>(() => undefined))
  const controllers = requestIds.map(() => new AbortController())
  for (const [index, controller] of controllers.entries()) {
    void getIssueTrackerPreview('/repo', 'tracker', `NGG-${index + 1}`, controller.signal)
  }
  for (const controller of controllers) controller.abort()
  const cancelled = vi.mocked(invoke).mock.calls
    .filter(([command]) => command === 'cancel_issue_tracker_preview')
    .map(([, args]) => (args as { requestId: string }).requestId)
  expect(cancelled.length).toBeGreaterThan(1)
  expect(cancelled).toEqual(requestIds)
  expect(nextId).toHaveBeenCalledTimes(controllers.length)
})

it('cancels a stale refresh after its preview request has resolved', async () => {
  const requestId = 'stale-preview'
  vi.stubGlobal('crypto', { randomUUID: () => requestId })
  vi.mocked(invoke).mockResolvedValue({ kind: 'notFound', connectionId: 'tracker', issueId: 'NGG-1' })
  const controller = new AbortController()
  await getIssueTrackerPreview('/repo', 'tracker', 'NGG-1', controller.signal)
  controller.abort()
  const cancelled = vi.mocked(invoke).mock.calls.filter(([command]) => command === 'cancel_issue_tracker_preview')
  expect(cancelled.length).toBeGreaterThan(0)
  expect(cancelled).toEqual([['cancel_issue_tracker_preview', { requestId }]])
})

it('marks an expired preview lookup as a refresh', async () => {
  vi.stubGlobal('crypto', { randomUUID: () => 'refresh-preview' })
  vi.mocked(invoke).mockResolvedValue({ kind: 'notFound', connectionId: 'tracker', issueId: 'NGG-1' })
  await getIssueTrackerPreview('/repo', 'tracker', 'NGG-1', new AbortController().signal, true)
  expect(invoke).toHaveBeenCalledWith('get_cancellable_issue_tracker_preview', {
    repoPath: '/repo', connectionId: 'tracker', issueId: 'NGG-1', requestId: 'refresh-preview', refresh: true,
  })
})
