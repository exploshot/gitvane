import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { useIssueIntakeRequests } from '@/composables/useIssueIntakeRequests'

describe('useIssueIntakeRequests', () => {
  it('routes automatic failures to tasks and manual failures to messages', () => {
    const recordFailure = vi.fn()
    const add = vi.fn()
    const loadError = ref<string | null>(null)
    const context = { loadError, background: { recordFailure }, messages: { add } } as unknown as Parameters<typeof useIssueIntakeRequests>[0]
    const intake = useIssueIntakeRequests(context)
    intake.failure('/repo', true, { code: 'ipc', message: 'offline' })
    expect(loadError.value).not.toBeNull()
    expect(recordFailure).toHaveBeenCalledOnce()
    expect(add).not.toHaveBeenCalled()
    intake.failure('/repo', false, { code: 'ipc', message: 'offline' })
    expect(add).toHaveBeenCalledOnce()
  })
})
