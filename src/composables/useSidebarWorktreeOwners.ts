import { ref, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { listAgentWorktreeOwners } from '@/api/agentRuns';
import { useRepositoryStore } from '@/stores/repository';
import { useShellStore } from '@/stores/shell';
import type { AgentRunId } from '@/types/generated/bindings';


export function useSidebarWorktreeOwners(store: ReturnType<typeof useRepositoryStore>, shell: ReturnType<typeof useShellStore>) {
  const { repoPath, worktreeLoadState, worktreeRows } = storeToRefs(store)
  const agentRunOwners = ref<Record<string, AgentRunId>>({})
  let ownerGeneration = 0
  watch(() => [repoPath.value, worktreeLoadState.value, JSON.stringify(worktreeRows.value.map(row => row.worktree.path))] as const, async ([path, state]) => {
    const generation = ++ownerGeneration
    agentRunOwners.value = {}
    if (path === null || (state !== 'ready' && state !== 'error')) return
    try {
      const snapshot = await listAgentWorktreeOwners(path)
      if (generation !== ownerGeneration || snapshot.state !== 'available') return
      const owners: Record<string, AgentRunId> = {}
      for (const row of snapshot.value.rows) {
        if (row.availability === 'available' && row.owner?.worktreePath === row.worktree.path) {
          owners[row.worktree.path] = row.owner.runId
        }
      }
      agentRunOwners.value = owners
    } catch {
      if (generation === ownerGeneration) agentRunOwners.value = {}
    }
  }, { immediate: true })
  async function openOwnerRun(worktreePath: string, expectedRunId: AgentRunId | undefined): Promise<void> {
    const path = repoPath.value
    if (path === null || expectedRunId === undefined) return
    try {
      const snapshot = await listAgentWorktreeOwners(path)
      if (repoPath.value !== path) return
      if (snapshot.state !== 'available') {
        agentRunOwners.value = {}
        return
      }
      const row = snapshot.value.rows.find(candidate => candidate.worktree.path === worktreePath)
      if (row === undefined || row.availability !== 'available' || row.owner === null || row.owner.worktreePath !== worktreePath || row.owner.runId !== expectedRunId) {
        agentRunOwners.value = Object.fromEntries(Object.entries(agentRunOwners.value).filter(([candidate]) => candidate !== worktreePath))
        return
      }
      agentRunOwners.value = { ...agentRunOwners.value, [worktreePath]: row.owner.runId }
      shell.openAgentRun(row.owner.runId)
    } catch {
      agentRunOwners.value = {}
    }
  }
  return { agentRunOwners, openOwnerRun }
}
