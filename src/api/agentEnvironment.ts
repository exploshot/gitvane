import { invoke } from '@tauri-apps/api/core'
import { AGENT_ENVIRONMENT_COPY, AGENT_ENVIRONMENT_SNAPSHOT_KEY_PATTERN } from '@/constants/agentEnvironment'

export interface AgentEnvironmentStatus {
  configured: boolean
  snapshotKey: string | null
  cached: boolean
  entries: number
  bytes: number
  budgetBytes: number
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function nonnegative(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function status(value: unknown): value is AgentEnvironmentStatus {
  return record(value) && typeof value.configured === 'boolean'
    && (value.snapshotKey === null || typeof value.snapshotKey === 'string'
      && AGENT_ENVIRONMENT_SNAPSHOT_KEY_PATTERN.test(value.snapshotKey))
    && typeof value.cached === 'boolean' && (!value.cached || value.configured)
    && value.configured === (value.snapshotKey !== null)
    && nonnegative(value.entries) && nonnegative(value.bytes) && nonnegative(value.budgetBytes)
    && value.bytes <= value.budgetBytes
}

export async function getAgentEnvironmentStatus(repoPath: string): Promise<AgentEnvironmentStatus> {
  const result: unknown = await invoke('get_agent_environment_status', { repoPath })
  if (!status(result)) throw new Error(AGENT_ENVIRONMENT_COPY.invalidResponse)
  return result
}

export async function rebuildAgentEnvironment(repoPath: string): Promise<string> {
  const result: unknown = await invoke('rebuild_agent_environment', { repoPath })
  if (typeof result !== 'string' || !AGENT_ENVIRONMENT_SNAPSHOT_KEY_PATTERN.test(result)) {
    throw new Error(AGENT_ENVIRONMENT_COPY.invalidResponse)
  }
  return result
}

export async function pruneAgentEnvironments(): Promise<number> {
  const result: unknown = await invoke('prune_agent_environments')
  if (!nonnegative(result)) throw new Error(AGENT_ENVIRONMENT_COPY.invalidResponse)
  return result
}
