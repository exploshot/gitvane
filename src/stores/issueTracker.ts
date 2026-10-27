import { defineStore } from 'pinia'
import { ref, shallowRef } from 'vue'
import { issueReferences, sanitizeIssueBindings } from '@/composables/issueReferences'
import { trackerFailureDetail } from '@/composables/issueErrors'
import type { IssueBindingFailure } from '@/composables/issueReferences'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { ISSUE_TRACKER_COPY as copy } from '@/constants/issueTracker'
import { ISSUE_TRACKER_BUSY_RETRY_MAX_DELAY_MS } from '@/constants/repositoryIssues'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { errorMessage, ipcErrorCode, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import { isCredentialPending } from '@/utils/transientErrors'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, RepositoryTrackerBinding, Result, TrackerConnection, TrackerConnectOutcome, TrackerProjectLookupFailure } from '@/types/generated/bindings'

type PartialConnection = Extract<TrackerConnectOutcome, { kind: 'partial' }>
type IssueTrackerOperation = 'load' | 'connect' | 'disconnect' | 'save-prefixes' | 'remove-prefixes'
const ISSUE_TRACKER_LOAD_IDENTITY = 'issue-tracker-load'
export const useIssueTrackerStore = defineStore('issueTracker', () => {
  const repoPath = ref<string | null>(null)
  const connections = shallowRef<TrackerConnection[]>([])
  const bindings = shallowRef<RepositoryTrackerBinding[]>([])
  const lookupFailures = shallowRef<TrackerProjectLookupFailure[]>([])
  const recovery = shallowRef<PartialConnection | null>(null)
  const loading = ref(false)
  const pending = ref(false)
  const error = ref<string | null>(null)
  const bindingFailure = ref<IssueBindingFailure | null>(null)
  const notice = ref<string | null>(null)
  const revision = ref(0)
  function reportPartial(partial: PartialConnection): void {
    useMessagesStore().add({ key: `issue-tracker:partial:${partial.connection.connectionId}`,
      severity: 'warning', source: copy.title, text: copy.partial,
      detail: partial.metadataError?.message ?? partial.cleanupError?.message })
  }
  let request = 0
  let mutation = 0
  let bindingMutation = false
  const message = (failure: IpcError) => `${failure.code}: ${failure.message}`
  async function waitForLoad<T>(read: () => Promise<Result<T, IpcError>>,
    current: () => boolean): Promise<Result<T, IpcError> | null> {
    let delayMs: number = TRANSIENT_READ_RETRY.waitDelayMs
    for (;;) {
      if (!current()) return null
      try {
        const result = await retryTransientRead(read)
        if (!current()) return null
        if (result.status !== 'error' || !isCredentialPending(result.error) && !isTransientBusy(result.error)) return result
      } catch (reason: unknown) {
        if (!current()) return null
        if (!isCredentialPending(reason) && !isTransientBusy(reason)) throw reason
      }
      await new Promise<void>(resolve => setTimeout(resolve, delayMs))
      delayMs = Math.min(ISSUE_TRACKER_BUSY_RETRY_MAX_DELAY_MS, delayMs * TRANSIENT_READ_RETRY.multiplier)
    }
  }
  function failureScope(operation: IssueTrackerOperation): string | null {
    return operation === 'connect' || operation === 'disconnect' ? null : repoPath.value
  }
  function failureIdentity(operation: IssueTrackerOperation, subject: string | null = null) {
    return { kind: 'message' as const, subject: JSON.stringify(['issue-tracker', failureScope(operation), operation, subject]) }
  }
  function reasonCode(reason: unknown): IpcError['code'] {
    const code = ipcErrorCode(reason)
    return code !== undefined && isIpcErrorCode(code) ? code : 'ipc'
  }
  function publishIssueTrackerFailure(operation: IssueTrackerOperation, code: IpcError['code'], failure: string,
    subject: string | null = null): void {
    if (isCredentialPending(code) || isTransientBusy(code)) return
    error.value = failure
    const identity = failureIdentity(operation, subject)
    useMessagesStore().add({ key: identity.subject, identity,
      failure: { kind: 'issue-tracker', code, repository: failureScope(operation) },
      severity: 'error', source: copy.title, text: failure,
      action: operation === 'load' ? { label: copy.retry, run: load } : undefined },
    { replace: true })
  }
  function dismissIssueTrackerFailure(operation: IssueTrackerOperation, subject: string | null = null): void {
    useMessagesStore().dismissIdentity(failureIdentity(operation, subject),
      { kind: 'issue-tracker', repository: failureScope(operation) })
  }
  function invalidate(): void { revision.value += 1; bindings.value = []; lookupFailures.value = [] }
  async function load(): Promise<void> {
    const token = ++request
    revision.value += 1
    const path = repoPath.value
    const background = useBackgroundTasksStore()
    const taskId = background.begin({ kind: 'issues', repoPath: path, subject: copy.title,
      identityKey: ISSUE_TRACKER_LOAD_IDENTITY })
    let loaded = false
    loading.value = true; error.value = null; bindingFailure.value = null; bindings.value = []; lookupFailures.value = []
    try {
      const [listed, configured] = await Promise.all([
        waitForLoad(() => commands.listIssueTrackerConnections(), () => token === request),
        path === null ? Promise.resolve(null) : waitForLoad(() => commands.getIssueTrackerBindings(path, false),
          () => token === request),
      ])
      if (token !== request || listed === null) return
      if (listed.status === 'error') { publishIssueTrackerFailure('load', listed.error.code, message(listed.error)); return }
      connections.value = listed.data
      if (configured?.status === 'error') { publishIssueTrackerFailure('load', configured.error.code, message(configured.error)); return }
      const next = sanitizeIssueBindings(configured === null ? [] : configured.data.bindings)
      bindingFailure.value = next.failure
      if (next.failure !== null) useMessagesStore().add({ key: JSON.stringify(['issue-tracker-bindings', path]),
        failure: { kind: 'issue-tracker-bindings', repository: path },
        severity: 'error', source: copy.title,
        text: next.failure === 'tooManyPrefixes' ? copy.invalidPrefixes : copy.failed })
      else useMessagesStore().dismissKey(JSON.stringify(['issue-tracker-bindings', path]))
      bindings.value = next.bindings
      lookupFailures.value = configured === null ? [] : configured.data.lookupFailures
      const lookupKeys = new Set(lookupFailures.value.map(lookup =>
        JSON.stringify(['issue-tracker-lookup', path, lookup.connectionId, lookup.projectKey])))
      const messages = useMessagesStore()
      for (const item of messages.items.filter(item => item.failure?.kind === 'issue-tracker-lookup'
        && item.failure.repository === path && !lookupKeys.has(item.key))) messages.dismiss(item.id)
      for (const lookup of lookupFailures.value) messages.add({
        key: JSON.stringify(['issue-tracker-lookup', path, lookup.connectionId, lookup.projectKey]),
        failure: { kind: 'issue-tracker-lookup', repository: path }, severity: 'warning', source: copy.title,
        text: copy.failed, detail: trackerFailureDetail(lookup.reason) })
      dismissIssueTrackerFailure('load')
      loaded = true
    } catch (reason: unknown) {
      if (token === request) publishIssueTrackerFailure('load', reasonCode(reason), errorMessage(reason, copy.unavailable))
    }
    finally {
      if (loaded) background.settle(taskId)
      else background.abandon(taskId)
      if (token === request) loading.value = false
    }
  }
  async function listConnections() {
    return retryTransientRead(() => commands.listIssueTrackerConnections())
  }
  function setRepository(path: string | null): void {
    const changed = repoPath.value !== path
    repoPath.value = path
    if (changed && bindingMutation) { mutation += 1; pending.value = false; bindingMutation = false }
    notice.value = null; invalidate(); void load()
  }
  async function mutate(operation: IssueTrackerOperation, subject: string,
    action: (isCurrent: () => boolean) => Promise<void>, binding: boolean): Promise<void> {
    if (pending.value) return
    const owner = repoPath.value
    const token = ++mutation
    const isCurrent = () => token === mutation && (!binding || owner === repoPath.value)
    bindingMutation = binding
    pending.value = true; error.value = null; notice.value = null; invalidate(); request += 1
    try { await action(isCurrent) }
    catch (reason: unknown) {
      if (isCurrent()) publishIssueTrackerFailure(operation, reasonCode(reason), errorMessage(reason, copy.failed), subject)
    }
    finally {
      if (isCurrent()) {
        const actionError = error.value
        await load()
        if (isCurrent()) {
          if (actionError !== null) error.value = actionError
          revision.value += 1; pending.value = false; bindingMutation = false
        }
      }
    }
  }
  async function connect(connection: TrackerConnection, token: string, email: string): Promise<void> {
    if (!connection.label.trim() || !connection.baseUrl.trim() || !token.trim()) { publishIssueTrackerFailure('connect', 'validation', copy.required, connection.connectionId); return }
    if (connection.source === 'jira' && !email.trim()) { publishIssueTrackerFailure('connect', 'validation', copy.emailRequired, connection.connectionId); return }
    if (recovery.value !== null && (recovery.value.connection.connectionId !== connection.connectionId || recovery.value.connection.baseUrl !== connection.baseUrl)) { publishIssueTrackerFailure('connect', 'validation', copy.partial, connection.connectionId); return }
    await mutate('connect', connection.connectionId, async isCurrent => {
      const result = connection.source === 'jira'
        ? await retryTransientRead(() => commands.connectJiraIssueTracker(connection, email, token))
        : await retryTransientRead(() => commands.connectIssueTracker(connection, token))
      if (!isCurrent()) return
      if (result.status === 'error') { publishIssueTrackerFailure('connect', result.error.code, message(result.error), connection.connectionId); return }
      if (result.data.kind === 'partial') { recovery.value = result.data; reportPartial(result.data); return }
      if (recovery.value?.connection.connectionId === connection.connectionId) recovery.value = null
      notice.value = copy.connected
      dismissIssueTrackerFailure('connect', connection.connectionId)
      useMessagesStore().dismissKey(`issue-tracker:partial:${connection.connectionId}`)
    }, false)
  }
  async function disconnect(connection: TrackerConnection): Promise<void> {
    await mutate('disconnect', connection.connectionId, async isCurrent => {
      const result = await retryTransientRead(() => commands.disconnectIssueTracker(connection))
      if (!isCurrent()) return
      if (result.status === 'error') { publishIssueTrackerFailure('disconnect', result.error.code, message(result.error), connection.connectionId); return }
      if (recovery.value?.connection.connectionId === connection.connectionId) recovery.value = null
      notice.value = copy.disconnected
      dismissIssueTrackerFailure('disconnect', connection.connectionId)
      useMessagesStore().dismissKey(`issue-tracker:partial:${connection.connectionId}`)
    }, false)
  }
  async function savePrefixes(connectionId: string, prefixes: string[]): Promise<void> {
    const path = repoPath.value
    if (path === null) { publishIssueTrackerFailure('save-prefixes', 'validation', copy.noRepository, connectionId); return }
    const binding: RepositoryTrackerBinding = { repositoryPath: path, connectionId, prefixes }
    try {
      if (prefixes.length === 0 || prefixes.some(prefix => !prefix) || new Set(prefixes).size !== prefixes.length) throw new RangeError(copy.invalidPrefixes)
      issueReferences('', [...bindings.value.filter(item => item.connectionId !== connectionId), binding])
    }
    catch { publishIssueTrackerFailure('save-prefixes', 'validation', copy.invalidPrefixes, connectionId); return }
    await mutate('save-prefixes', connectionId, async isCurrent => {
      const result = await retryTransientRead(() => commands.putIssueTrackerBinding(binding))
      if (!isCurrent()) return
      if (result.status === 'error') publishIssueTrackerFailure('save-prefixes', result.error.code, message(result.error), connectionId)
      else {
        notice.value = copy.bound
        dismissIssueTrackerFailure('save-prefixes', connectionId)
      }
    }, true)
  }
  async function removePrefixes(connectionId: string): Promise<void> {
    const path = repoPath.value
    if (path === null) return
    await mutate('remove-prefixes', connectionId, async isCurrent => {
      const result = await retryTransientRead(() => commands.removeIssueTrackerBinding(path, connectionId))
      if (!isCurrent()) return
      if (result.status === 'error') publishIssueTrackerFailure('remove-prefixes', result.error.code, message(result.error), connectionId)
      else {
        notice.value = copy.unbound
        dismissIssueTrackerFailure('remove-prefixes', connectionId)
      }
    }, true)
  }
  return { repoPath, connections, bindings, lookupFailures, recovery, loading, pending, error, bindingFailure, notice, revision,
    setRepository, load, listConnections, connect, disconnect, savePrefixes, removePrefixes }
})
