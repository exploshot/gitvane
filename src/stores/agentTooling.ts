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
  const error = ref<AgentToolingFailure | null>(null)
  const previewError = ref<AgentToolingFailure | null>(null)
  const auditError = ref<AgentToolingFailure | null>(null)
  const scopeError = ref<AgentToolingFailure | null>(null)
  const configurationError = ref<AgentToolingFailure | null>(null)
  let expiryTimer: ReturnType<typeof setTimeout> | null = null
  let generation = 0
  let previewRequest = 0
  let auditRequest = 0
  let scopeRequest = 0
  let configurationRequest = 0

  function reportFailure(kind: string, reason: unknown): AgentToolingFailure {
    const failed = failure(reason)
    useMessagesStore().add({ key: JSON.stringify([repositoryPath.value, runId.value, kind, failed.refusal]),
      severity: 'error', source: AGENT_TOOLING_COPY.loading, text: agentToolingFailureLabel(failed) })
    return failed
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
    error.value = null
    previewError.value = null
    auditError.value = null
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
    previewError.value = null
    try {
      const result = await previewRunToolGrant(path, selectedRun)
      if (!current(path, selectedRun, epoch) || request !== previewRequest) return
      if (result.runId !== selectedRun) throw new Error(AGENT_TOOLING_COPY.failed)
      preview.value = result
    } catch (reason) {
      if (current(path, selectedRun, epoch) && request === previewRequest) previewError.value = reportFailure('preview', reason)
    }
  }

  async function refreshCalls(): Promise<void> {
    const path = repositoryPath.value
    const selectedRun = runId.value
    if (path === null || selectedRun === null) return
    const epoch = generation
    const request = ++auditRequest
    calls.value = []
    auditError.value = null
    try {
      const result = await listRunToolCalls(path, selectedRun)
      if (!current(path, selectedRun, epoch) || request !== auditRequest) return
      if (result.some(call => call.runId !== selectedRun)) throw new Error(AGENT_TOOLING_COPY.failed)
      calls.value = result
    } catch (reason) {
      if (current(path, selectedRun, epoch) && request === auditRequest) auditError.value = reportFailure('audit', reason)
    }
  }

  async function refreshScope(): Promise<void> {
    const epoch = generation
    const request = ++scopeRequest
    scope.value = null
    scopeError.value = null
    try {
      const result = await getToolApprovalScope()
      if (generation === epoch && request === scopeRequest) scope.value = result
    } catch (reason) {
      if (generation === epoch && request === scopeRequest) scopeError.value = reportFailure('scope', reason)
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
      if (current(path, selectedRun, epoch) && request === configurationRequest) configuration.value = result
    } catch (reason) {
      if (current(path, selectedRun, epoch) && request === configurationRequest) configurationError.value = reportFailure('configuration', reason)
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
    error.value = null
    try {
      const result = await setToolApprovalScope(next)
      if (generation === epoch) scope.value = result
    } catch (reason) {
      if (generation === epoch) error.value = reportFailure('scope-change', reason)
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
    error.value = null
    setGrant(null)
    try {
      const result = await approveRunToolGrant(path, selectedRun, tools)
      if (!current(path, selectedRun, epoch)) return
      if (result.runId !== selectedRun || result.fence !== inspected.fence
        || result.configurationDigest !== inspected.configurationDigest) throw new Error(AGENT_TOOLING_COPY.grantStale)
      setGrant(result)
    } catch (reason) {
      if (current(path, selectedRun, epoch)) error.value = reportFailure('approve', reason)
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
    error.value = null
    try {
      const result = await setMcpServerActivation(path, serverId, definitionDigest, active)
      if (!current(path, selectedRun, epoch)) return
      if (result.serverId !== serverId || result.definitionDigest !== definitionDigest || result.active !== active) {
        throw new Error(AGENT_TOOLING_COPY.failed)
      }
      preview.value = null
      setGrant(null)
      await Promise.all([refreshPreview(), refreshConfiguration()])
    } catch (reason) {
      if (generation === epoch) error.value = reportFailure('activation', reason)
    } finally {
      if (generation === epoch) busy.value = false
    }
  }

  return {
    repositoryPath, runId, scope, preview, grant, grantState, calls, configuration,
    busy, loading, error, previewError, auditError, scopeError, configurationError,
    open, reset, refreshScope, refreshPreview, refreshCalls, refreshConfiguration, changeScope, approve, setActivation,
  }
})
