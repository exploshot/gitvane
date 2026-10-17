import { defineStore } from 'pinia'

import { FlowApiError, parseFlowYaml } from '@/api/flows'
import { FLOW_COPY, FLOW_MAX_YAML_BYTES, FLOW_VALIDATION_COPY, FLOW_WORKSPACE_FAILURE_IDENTITY, FLOW_WORKSPACE_FAILURE_KEY } from '@/constants/flows'
import type { FlowWorkspaceFailureIdentity } from '@/constants/flows'
import { useMessagesStore } from '@/stores/messages'

function flowFailureText(reason: unknown): string {
  if (reason instanceof FlowApiError) return FLOW_VALIDATION_COPY[reason.ipcError.code] ?? FLOW_COPY.operationFailed
  return FLOW_COPY.operationFailed
}

export const useFlowWorkspaceOperationsStore = defineStore('flowWorkspaceOperations', () => {
  function reject(repository: string | null, identityKey: FlowWorkspaceFailureIdentity, message: string): void {
    const subject = JSON.stringify([repository, FLOW_COPY.title, identityKey])
    useMessagesStore().add({ key: `${FLOW_WORKSPACE_FAILURE_KEY}:${subject}`,
      identity: { kind: 'component-progress', subject },
      failure: { kind: 'component-progress', repository }, severity: 'error',
      source: FLOW_COPY.title, text: message })
  }

  async function run<T>(repository: string | null, identityKey: FlowWorkspaceFailureIdentity,
    current: () => boolean, operation: () => Promise<T>, failureMessage?: string): Promise<T> {
    try {
      return await operation()
    } catch (reason: unknown) {
      if (current()) reject(repository, identityKey, failureMessage ?? flowFailureText(reason))
      throw reason
    }
  }

  async function readImportFile(repository: string | null, file: File, current: () => boolean): Promise<
    { status: 'ok'; text: string } | { status: 'error'; message: string }> {
    if (file.size > FLOW_MAX_YAML_BYTES) {
      if (current()) reject(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, FLOW_VALIDATION_COPY.flow_yaml)
      return { status: 'error', message: FLOW_VALIDATION_COPY.flow_yaml }
    }
    try {
      return { status: 'ok', text: await file.text() }
    } catch {
      if (current()) reject(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, FLOW_COPY.fileReadFailed)
      return { status: 'error', message: FLOW_COPY.fileReadFailed }
    }
  }

  function parseYamlForFlow(repository: string | null, text: string, expectedId: string,
    current: () => boolean) {
    return run(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.yaml, current, async () => {
      const parsed = await parseFlowYaml(text)
      if (parsed.id !== expectedId) throw new FlowApiError({ code: 'flow_identity', message: FLOW_VALIDATION_COPY.flow_identity })
      return parsed
    })
  }

  return { run, readImportFile, parseYamlForFlow }
})
