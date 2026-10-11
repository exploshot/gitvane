import { computed, onUnmounted, ref, watch } from 'vue'

import { STACK_CONFLICT_AGENT_COPY as copy, STACK_CONFLICT_AGENT_POLL_MS } from '@/constants/stackConflictAgent'
import { commands } from '@/api/ipcCommands'
import type { AgentRun, ConflictAgentProposal, ConflictResolution } from '@/types/generated/bindings'

export function useStackConflictAgent(props: { repoPath: string; operationId: string; branchName: string }, onApplied: () => void) {
  const available = ref(false)
  const resourceUnavailable = ref(false)
  const busy = ref(false)
  const runId = ref<string | null>(null)
  const draft = ref<ConflictAgentProposal | null>(null)
  const applied = ref(false)
  const account = ref<{ id: string; model: string } | null>(null)
  const showHook = computed(() => !resourceUnavailable.value && (available.value || runId.value !== null || applied.value))
  let generation = 0
  let pollTimer: ReturnType<typeof setTimeout> | null = null

  function cancelPoll(): void {
    if (pollTimer !== null) clearTimeout(pollTimer)
    pollTimer = null
  }

  async function refreshAvailability(current: number): Promise<void> {
    try {
      const saved = await commands.getConflictAgentDraft(
        props.repoPath, props.operationId, props.branchName,
      )
      if (current !== generation || saved.status === 'error') return
      if (saved.data !== null) {
        runId.value = saved.data.runId
        draft.value = saved.data.proposal
        if (saved.data.proposal === null) {
          busy.value = true
          void poll(current)
        }
      }
    } catch {
      return
    }
    try {
      const runtime = await commands.conflictAgentAvailable(props.repoPath)
      if (current !== generation || runtime.status === 'error' || runtime.data === null) return
      account.value = { id: runtime.data.accountId, model: runtime.data.modelId }
      available.value = true
    } catch {
      if (current === generation) available.value = false
    }
  }

  watch(() => [props.repoPath, props.operationId, props.branchName] as const, () => {
    generation += 1
    cancelPoll()
    available.value = false
    resourceUnavailable.value = false
    busy.value = false
    runId.value = null
    draft.value = null
    applied.value = false
    account.value = null
    void refreshAvailability(generation)
  }, { immediate: true })

  onUnmounted(() => {
    generation += 1
    cancelPoll()
  })

  function schedulePoll(current: number): void {
    pollTimer = setTimeout(() => { void poll(current) }, STACK_CONFLICT_AGENT_POLL_MS)
  }

  async function poll(current: number): Promise<void> {
    const id = runId.value
    if (current !== generation || id === null) return
    try {
      const result = await commands.getAgentRun(id)
      if (current !== generation || result.status === 'error') {
        if (current === generation) busy.value = false
        return
      }
      const run: AgentRun = result.data
      if (run.state === 'completed') {
        const proposal = await commands.getConflictAgentProposal(
          { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, id,
        )
        if (current !== generation) return
        if (proposal.status === 'error') {
          busy.value = false
          if (proposal.error.refusal?.kind === 'conflictAgent' && proposal.error.refusal.reason === 'unavailable') {
            available.value = false
            resourceUnavailable.value = true
            return
          }
            return
        }
        draft.value = proposal.data
        busy.value = false
        return
      }
      if (run.state === 'failed' || run.state === 'cancelled' || run.state === 'recoveryBlocked') {
        busy.value = false
        return
      }
      schedulePoll(current)
    } catch {
      if (current === generation) busy.value = false
    }
  }

  async function start(): Promise<void> {
    const selected = account.value
    if (!available.value || busy.value || selected === null) return
    busy.value = true
    const current = generation
    try {
      const result = await commands.dispatchConflictAgent(
        { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, selected.id, selected.model,
      )
      if (current !== generation) return
      if (result.status === 'error') {
        busy.value = false
        if (result.error.refusal?.kind === 'conflictAgent' && result.error.refusal.reason === 'unavailable') {
          available.value = false
          resourceUnavailable.value = true
          return
        }
        return
      }
      runId.value = result.data.runId
      schedulePoll(current)
    } catch {
      if (current === generation) busy.value = false
    }
  }

  async function accept(): Promise<void> {
    const id = runId.value
    if (id === null || draft.value === null || busy.value) return
    busy.value = true
    const current = generation
    try {
      const result = await commands.acceptConflictAgentProposal(
        { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, id, true,
      )
      if (current !== generation) return
      busy.value = false
      if (result.status === 'error') {
        if (result.error.refusal?.kind === 'conflictAgent' && result.error.refusal.reason === 'unavailable') {
          available.value = false
          resourceUnavailable.value = true
          return
        }
        return
      }
      draft.value = null
      runId.value = null
      applied.value = true
      onApplied()
    } catch {
      if (current === generation) busy.value = false
    }
  }

  async function reject(): Promise<void> {
    const id = runId.value
    if (id === null || draft.value === null || busy.value) return
    busy.value = true
    const current = generation
    try {
      const result = await commands.discardConflictAgentProposal(
        props.repoPath, props.operationId, props.branchName, id,
      )
      if (current !== generation) return
      busy.value = false
      if (result.status === 'error') {
        if (result.error.refusal?.kind === 'conflictAgent' && result.error.refusal.reason === 'unavailable') {
          available.value = false
          resourceUnavailable.value = true
          return
        }
        return
      }
      draft.value = null
      runId.value = null
    } catch {
      if (current === generation) busy.value = false
    }
  }

  function resolutionLabel(resolution: ConflictResolution): string {
    switch (resolution.choice.kind) {
      case 'ours': return copy.ours
      case 'theirs': return copy.theirs
      case 'merged': return copy.merged
    }
  }

  function mergedPreview(resolution: ConflictResolution): string | null {
    if (resolution.choice.kind !== 'merged') return null
    try {
      return new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(resolution.choice.content))
    } catch {
      return copy.binary(resolution.choice.content.length)
    }
  }

  return { showHook, draft, applied, available, busy, start, accept, reject, resolutionLabel, mergedPreview }
}
