import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useIssueIntakeRequestsStore } from '@/stores/issueIntakeRequests'

describe('useIssueIntakeRequests', () => {
  it('routes automatic failures to tasks and manual failures to messages', () => {
    const recordFailure = vi.fn()
    const add = vi.fn()
    const loadError = ref<string | null>(null)
    setActivePinia(createPinia())
    const context = { loadError, background: { recordFailure }, messages: { add } } as unknown as Parameters<ReturnType<typeof useIssueIntakeRequestsStore>['create']>[0]
    const intake = useIssueIntakeRequestsStore().create(context)
    intake.failure('/repo', true, { code: 'ipc', message: 'offline' })
    expect(loadError.value).not.toBeNull()
    expect(recordFailure).toHaveBeenCalledOnce()
    expect(add).not.toHaveBeenCalled()
    intake.failure('/repo', false, { code: 'ipc', message: 'offline' })
    expect(add).toHaveBeenCalledOnce()
  })
})
