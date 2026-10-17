import { computed, onScopeDispose, ref } from 'vue'
import { defineStore } from 'pinia'
import {
  approveRunToolGrant, getToolApprovalScope, getToolingConfigurationStatus, listRunToolCalls, previewRunToolGrant,
  setMcpServerActivation, setToolApprovalScope,
  AgentToolingApiError,
} from '@/api/agentTooling'
import { AGENT_TOOLING_COPY, AGENT_TOOLING_MAX_TIMEOUT_MS, agentToolingFailureLabel } from '@/constants/agentTooling'
import { useMessagesStore } from '@/stores/messages'
import type { AgentToolingFailure } from '@/constants/agentTooling'
import type {
  AgentRunId, GitVaneTool, RunToolGrant, RunToolGrantPreview,
  ToolApprovalScope, ToolCallRecord, ToolingConfigurationStatus,
} from '@/types/generated/bindings'

function failure(reason: unknown): AgentToolingFailure {
  const refusal = reason instanceof AgentToolingApiError && reason.ipcError.refusal?.kind === 'agentTooling'
    ? reason.ipcError.refusal.reason : null
  const message = reason instanceof Error ? reason.message : AGENT_TOOLING_COPY.failed
  return { message, refusal }
}

type AgentToolingOperation = 'preview' | 'audit' | 'scope' | 'configuration' | 'scope-change' | 'approve' | 'activation'

export const useAgentToolingStore = defineStore('agentTooling', () => {
  const repositoryPath = ref<string | null>(null)
  const runId = ref<AgentRunId | null>(null)
  const scope = ref<ToolApprovalScope | null>(null)
  const preview = ref<RunToolGrantPreview | null>(null)
  const grant = ref<RunToolGrant | null>(null)
  const grantExpired = ref(false)
  const currentTimeMs = ref(Date.now())
  const calls = ref<ToolCallRecord[]>([])
  const configuration = ref<ToolingConfigurationStatus | null>(null)
  const busy = ref(false)
  const loading = ref(false)
  const scopeError = ref<AgentToolingFailure | null>(null)
  const configurationError = ref<AgentToolingFailure | null>(null)
  let expiryTimer: ReturnType<typeof setTimeout> | null = null
  let generation = 0
  let previewRequest = 0
  let auditRequest = 0
  let scopeRequest = 0
  let configurationRequest = 0

  function failureKey(kind: AgentToolingOperation, subject: string | null = null): string {
    const globalScope = kind === 'scope' || kind === 'scope-change'
    return JSON.stringify([globalScope ? null : repositoryPath.value, globalScope ? null : runId.value, kind, subject])
  }

  function reportFailure(kind: AgentToolingOperation, reason: unknown, subject: string | null = null,
    retry?: () => Promise<void>, available?: () => boolean): AgentToolingFailure {
    const failed = failure(reason)
    useMessagesStore().add({ key: failureKey(kind, subject),
      severity: 'error', source: AGENT_TOOLING_COPY.loading, text: agentToolingFailureLabel(failed),
      action: retry === undefined ? undefined : { label: AGENT_TOOLING_COPY.retry,
        disabled: () => available?.() === false, run: retry } })
    return failed
  }

  function dismissFailure(kind: AgentToolingOperation, subject: string | null = null): void {
    useMessagesStore().dismissKey(failureKey(kind, subject))
  }

  const grantState = computed<'absent' | 'stale' | 'expired' | 'current'>(() => {
    if (grant.value === null) return 'absent'
    if (preview.value === null || grant.value.runId !== preview.value.runId
      || grant.value.fence !== preview.value.fence
      || grant.value.configurationDigest !== preview.value.configurationDigest) return 'stale'
    if (grantExpired.value || currentTimeMs.value >= grant.value.expiresAtMs) return 'expired'
    return 'current'
  })

  function current(path: string, selectedRun: AgentRunId | null, epoch: number): boolean {
    return generation === epoch && repositoryPath.value === path && runId.value === selectedRun
  }

  function updateGrantExpiry(): void {
    const issued = grant.value
    if (issued === null) return
    currentTimeMs.value = Date.now()
    const remaining = issued.expiresAtMs - currentTimeMs.value
    if (remaining <= 0) {
      grantExpired.value = true
      return
    }
    expiryTimer = setTimeout(updateGrantExpiry, Math.min(remaining, AGENT_TOOLING_MAX_TIMEOUT_MS))
  }

  function setGrant(issued: RunToolGrant | null): void {
    if (expiryTimer !== null) clearTimeout(expiryTimer)
    expiryTimer = null
    grant.value = issued
    grantExpired.value = false
    updateGrantExpiry()
  }

  onScopeDispose(() => {
    if (expiryTimer !== null) clearTimeout(expiryTimer)
    expiryTimer = null
  })

  function reset(): void {
    generation += 1
    previewRequest += 1
    auditRequest += 1
    scopeRequest += 1
    configurationRequest += 1
    repositoryPath.value = null
    runId.value = null
    scope.value = null
    preview.value = null
    setGrant(null)
    calls.value = []
    configuration.value = null
    busy.value = false
    loading.value = false
    scopeError.value = null
    configurationError.value = null
  }

  async function refreshPreview(): Promise<void> {
    const path = repositoryPath.value
    const selectedRun = runId.value
    if (path === null || selectedRun === null) return
    const epoch = generation
    const request = ++previewRequest
    preview.value = null
    try {
      const result = await previewRunToolGrant(path, selectedRun)
      if (!current(path, selectedRun, epoch) || request !== previewRequest) return
      if (result.runId !== selectedRun) throw new Error(AGENT_TOOLING_COPY.failed)
      preview.value = result
      dismissFailure('preview')
    } catch (reason) {
      if (current(path, selectedRun, epoch) && request === previewRequest) reportFailure('preview', reason, null,
        refreshPreview, () => current(path, selectedRun, epoch))
    }
  }

  async function refreshCalls(): Promise<void> {
    const path = repositoryPath.value
    const selectedRun = runId.value
    if (path === null || selectedRun === null) return
    const epoch = generation
    const request = ++auditRequest
    calls.value = []
    try {
      const result = await listRunToolCalls(path, selectedRun)
      if (!current(path, selectedRun, epoch) || request !== auditRequest) return
      if (result.some(call => call.runId !== selectedRun)) throw new Error(AGENT_TOOLING_COPY.failed)
      calls.value = result
      dismissFailure('audit')
    } catch (reason) {
      if (current(path, selectedRun, epoch) && request === auditRequest) reportFailure('audit', reason, null,
        refreshCalls, () => current(path, selectedRun, epoch))
    }
  }

  async function refreshScope(): Promise<void> {
    const epoch = generation
    const request = ++scopeRequest
    scope.value = null
    scopeError.value = null
    try {
      const result = await getToolApprovalScope()
      if (generation === epoch && request === scopeRequest) {
        scope.value = result
        dismissFailure('scope')
      }
    } catch (reason) {
      if (generation === epoch && request === scopeRequest) scopeError.value = reportFailure('scope', reason, null,
        refreshScope, () => generation === epoch)
    }
  }

  async function refreshConfiguration(): Promise<void> {
    const path = repositoryPath.value
    const selectedRun = runId.value
    if (path === null) return
    const epoch = generation
    const request = ++configurationRequest
    configuration.value = null
    configurationError.value = null
    try {
      const result = await getToolingConfigurationStatus(path, selectedRun)
      if (current(path, selectedRun, epoch) && request === configurationRequest) {
        configuration.value = result
        dismissFailure('configuration')
      }
    } catch (reason) {
      if (current(path, selectedRun, epoch) && request === configurationRequest) configurationError.value = reportFailure('configuration', reason,
        null, refreshConfiguration, () => current(path, selectedRun, epoch))
    }
  }

  async function open(path: string | null, selectedRun: AgentRunId | null): Promise<void> {
    if (repositoryPath.value === path && runId.value === selectedRun) return
    reset()
    if (path === null) return
    repositoryPath.value = path
    runId.value = selectedRun
    const epoch = generation
    loading.value = true
    await Promise.all([refreshScope(), refreshPreview(), refreshCalls(), refreshConfiguration()])
    if (current(path, selectedRun, epoch)) loading.value = false
  }

  async function changeScope(next: ToolApprovalScope): Promise<void> {
    if (busy.value || scope.value === null) return
    const epoch = generation
    busy.value = true
    try {
      const result = await setToolApprovalScope(next)
      if (generation === epoch) {
        scope.value = result
        dismissFailure('scope-change', JSON.stringify(next))
      }
    } catch (reason) {
      if (generation === epoch) reportFailure('scope-change', reason, JSON.stringify(next),
        () => changeScope(next), () => generation === epoch && !busy.value)
    } finally {
      if (generation === epoch) busy.value = false
    }
  }

  async function approve(tools: GitVaneTool[]): Promise<void> {
    const path = repositoryPath.value
    const selectedRun = runId.value
    const inspected = preview.value
    if (busy.value || path === null || selectedRun === null || inspected === null || tools.length === 0
      || tools.some(tool => !inspected.policyDecisions.some(row => row.tool === tool && row.decision === 'allowed'))) return
    const epoch = generation
    busy.value = true
    setGrant(null)
    try {
      const result = await approveRunToolGrant(path, selectedRun, tools)
      if (!current(path, selectedRun, epoch)) return
      if (result.runId !== selectedRun || result.fence !== inspected.fence
        || result.configurationDigest !== inspected.configurationDigest) throw new Error(AGENT_TOOLING_COPY.grantStale)
      setGrant(result)
      dismissFailure('approve', JSON.stringify([...tools].sort()))
    } catch (reason) {
      if (current(path, selectedRun, epoch)) reportFailure('approve', reason, JSON.stringify([...tools].sort()),
        () => approve(tools), () => current(path, selectedRun, epoch) && !busy.value)
    } finally {
      if (current(path, selectedRun, epoch)) busy.value = false
    }
  }

  async function setActivation(serverId: string, active: boolean): Promise<void> {
    const path = repositoryPath.value
    const server = configuration.value?.servers.find(row => row.serverId === serverId)
    if (busy.value || path === null || server === undefined) return
    let definitionDigest: string
    if (active) {
      if (server.definition === null) return
      definitionDigest = server.effectiveDigest
    } else {
      if (server.activation === null) return
      definitionDigest = server.activation.definitionDigest
    }
    const epoch = generation
    const selectedRun = runId.value
    busy.value = true
    try {
      const result = await setMcpServerActivation(path, serverId, definitionDigest, active)
      if (!current(path, selectedRun, epoch)) return
      if (result.serverId !== serverId || result.definitionDigest !== definitionDigest || result.active !== active) {
        throw new Error(AGENT_TOOLING_COPY.failed)
      }
      preview.value = null
      setGrant(null)
      await Promise.all([refreshPreview(), refreshConfiguration()])
      if (current(path, selectedRun, epoch)) dismissFailure('activation', JSON.stringify([serverId, definitionDigest, active]))
    } catch (reason) {
      if (generation === epoch) reportFailure('activation', reason, JSON.stringify([serverId, definitionDigest, active]),
        () => setActivation(serverId, active), () => current(path, selectedRun, epoch) && !busy.value)
    } finally {
      if (generation === epoch) busy.value = false
    }
  }

  return {
    repositoryPath, runId, scope, preview, grant, grantState, calls, configuration,
    busy, loading, scopeError, configurationError,
    open, reset, refreshScope, refreshPreview, refreshCalls, refreshConfiguration, changeScope, approve, setActivation,
  }
})
