import { describe, expect, it } from 'vitest'
import { ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useIssueIntakeRequestsStore } from '@/stores/issueIntakeRequests'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { ISSUE_SOURCE_IDS, REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'

describe('useIssueIntakeRequests', () => {
  it('publishes automatic and manual failures once from the owning store', () => {
    const loadError = ref<string | null>(null)
    setActivePinia(createPinia())
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const context = { props: { repoPath: '/repo' }, state: ref({ kind: 'ready' }), source: ref(ISSUE_SOURCE_IDS.all),
      trackerListReady: ref(false), trackerBindings: ref([]), trackerLoading: ref(false), trackerError: ref(null),
      loadError, background: tasks, messages } as unknown as Parameters<ReturnType<typeof useIssueIntakeRequestsStore>['create']>[0]
    const intake = useIssueIntakeRequestsStore().create(context)
    intake.failure('/repo', true, { code: 'ipc', message: 'offline' })
    expect(loadError.value).not.toBeNull()
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(REPOSITORY_ISSUES_COPY.loadFailed)
    messages.clear()
    intake.failure('/repo', false, { code: 'ipc', message: 'offline' })
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(REPOSITORY_ISSUES_COPY.loadFailed)
  })
})
