import { defineStore } from 'pinia'
import { ref } from 'vue'
import { getAgentEnvironmentStatus, pruneAgentEnvironments, rebuildAgentEnvironment } from '@/api/agentEnvironment'
import type { AgentEnvironmentStatus } from '@/api/agentEnvironment'
import { AGENT_ENVIRONMENT_COPY } from '@/constants/agentEnvironment'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'

type EnvironmentAction = 'load' | 'rebuild' | 'prune'

export const useAgentEnvironmentStore = defineStore('agentEnvironment', () => {
  const repositoryPath = ref<string | null>(null)
  const status = ref<AgentEnvironmentStatus | null>(null)
  const pending = ref(false)
  let generation = 0

  function reset(): void {
    generation += 1
    repositoryPath.value = null
    status.value = null
    pending.value = false
  }

  async function execute(path: string, action: EnvironmentAction): Promise<void> {
    if (pending.value && repositoryPath.value === path) return
    const epoch = ++generation
    repositoryPath.value = path
    pending.value = true
    if (action === 'load') status.value = null
    const copy = AGENT_ENVIRONMENT_COPY
    const subject = action === 'load' ? copy.progressLoad
      : action === 'rebuild' ? copy.progressRebuild : copy.progressPrune
    const fallback = action === 'load' ? copy.loadFailed
      : action === 'rebuild' ? copy.rebuildFailed : copy.pruneFailed
    const tasks = useBackgroundTasksStore()
    const task = tasks.begin({ kind: 'component-progress', repoPath: path, subject,
      identityKey: `agent-environment:${action}` })
    try {
      if (action === 'rebuild') await rebuildAgentEnvironment(path)
      if (action === 'prune') await pruneAgentEnvironments()
      const fresh = await getAgentEnvironmentStatus(path)
      if (generation === epoch) {
        status.value = fresh
        useMessagesStore().dismissKey(`agent-environment:${action}:${path}`)
      }
      tasks.settle(task)
    } catch (reason: unknown) {
      tasks.abandon(task)
      if (generation !== epoch) return
      useMessagesStore().add({ key: `agent-environment:${action}:${path}`,
        identity: { kind: 'agent-run', subject: `environment:${action}:${path}` },
        failure: { kind: 'agent-environment', code: ipcErrorCode(reason), repository: path },
        severity: 'error', source: copy.title, text: errorMessage(reason, fallback) })
    } finally {
      if (generation === epoch) pending.value = false
    }
  }

  function open(path: string | null): Promise<void> {
    if (path === null) {
      reset()
      return Promise.resolve()
    }
    return execute(path, 'load')
  }

  return { repositoryPath, status, pending, reset, open,
    refresh: (path: string) => execute(path, 'load'),
    rebuild: (path: string) => execute(path, 'rebuild'),
    prune: (path: string) => execute(path, 'prune') }
})
