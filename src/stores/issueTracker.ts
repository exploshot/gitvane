import { defineStore } from 'pinia'
import { computed, ref, shallowReactive, shallowRef } from 'vue'
import { issueReferences, sanitizeIssueBindings } from '@/composables/issueReferences'
import { trackerFailureDetail } from '@/composables/issueErrors'
import type { IssueBindingFailure } from '@/composables/issueReferences'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { ISSUE_TRACKER_COPY as copy, ISSUE_TRACKER_MUTATION_REPLAY } from '@/constants/issueTracker'
import { ISSUE_TRACKER_BUSY_RETRY_MAX_DELAY_MS } from '@/constants/repositoryIssues'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isPendingOperation, isTransientBusy, retryTransientRead, transientWaitExpired, waitDeadlineExceeded } from '@/utils/ipcError'
import { isCredentialPending } from '@/utils/transientErrors'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, RepositoryTrackerBinding, Result, TrackerConnection, TrackerConnectOutcome, TrackerProjectLookupFailure } from '@/types/generated/bindings'

type PartialConnection = Extract<TrackerConnectOutcome, { kind: 'partial' }>
type IssueTrackerOperation = 'load' | 'connect' | 'disconnect' | 'save-prefixes' | 'remove-prefixes'
const ISSUE_TRACKER_LOAD_IDENTITY = 'issue-tracker-load'
type MutationWait = { kind: 'credential' | 'busy'; code: IpcError['code']; message: string }
type MutationResult = MutationWait | { kind: 'failure'; code: IpcError['code']; message: string } | null
type MutationAction = (isCurrent: () => boolean) => Promise<MutationResult>
interface WaitingMutation {
  operation: IssueTrackerOperation
  subject: string
  action: MutationAction
  binding: boolean
  owner: string | null
  wait: MutationWait
  busyResponses: number
  epoch: number
  taskId: BackgroundTaskId
  timer: ReturnType<typeof setTimeout> | null
}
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
  let nextEpoch = 0
  let bindingMutation = false
  const activeEpochs = new Map<string, { epoch: number; operation: IssueTrackerOperation; subject: string }>()
  const waiting = shallowReactive(new Map<string, WaitingMutation>())
  const runningReplays = new Set<string>()
  const deferredCredentialReplay = new Set<string>()
  const credentialWaiting = computed(() => [...waiting.values()].some(entry => entry.wait.kind === 'credential'))
  const message = (failure: IpcError) => `${failure.code}: ${failure.message}`
  async function waitForLoad<T>(read: () => Promise<Result<T, IpcError>>,
    current: () => boolean): Promise<Result<T, IpcError> | null> {
    let delayMs: number = TRANSIENT_READ_RETRY.waitDelayMs
    const startedAt = Date.now()
    for (;;) {
      if (!current()) return null
      if (transientWaitExpired(startedAt)) return waitDeadlineExceeded()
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
  function failureScope(operation: IssueTrackerOperation, owner: string | null): string | null {
    return operation === 'connect' || operation === 'disconnect' ? null : owner
  }
  function failureIdentity(operation: IssueTrackerOperation, subject: string | null = null, owner: string | null = repoPath.value) {
    return { kind: 'message' as const, subject: JSON.stringify(['issue-tracker', failureScope(operation, owner), operation, subject]) }
  }
  function reasonCode(reason: unknown): IpcError['code'] {
    const code = ipcErrorCode(reason)
    return code !== undefined && isIpcErrorCode(code) ? code : 'ipc'
  }
  function publishIssueTrackerFailure(operation: IssueTrackerOperation, code: IpcError['code'], failure: string,
    subject: string | null = null, owner: string | null = repoPath.value, visible = true,
    exhaustedTransient = false): void {
    if (isNonFailureOperation(code)) return
    if (visible) error.value = failure
    const identity = failureIdentity(operation, subject, owner)
    useMessagesStore().add({ key: identity.subject, identity,
      failure: { kind: 'issue-tracker', code, repository: failureScope(operation, owner) },
      severity: 'error', source: copy.title, text: failure,
      action: operation === 'load' ? { label: copy.retry, run: load } : undefined },
    { replace: true, exhaustedTransient })
  }
  function dismissIssueTrackerFailure(operation: IssueTrackerOperation, subject: string | null = null,
    owner: string | null = repoPath.value): void {
    useMessagesStore().dismissIdentity(failureIdentity(operation, subject, owner),
      { kind: 'issue-tracker', repository: failureScope(operation, owner) })
  }
  function invalidate(): void { revision.value += 1; bindings.value = []; lookupFailures.value = [] }
  async function load(): Promise<void> {
    const token = ++request
    revision.value += 1
    const path = repoPath.value
    const background = useBackgroundTasksStore()
    background.abandonOwner(ISSUE_TRACKER_LOAD_IDENTITY, ['issues'])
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
    if (changed) drainDeferredCredentialReplay()
  }
  function waitFor(reason: unknown, fallback: string): MutationWait | null {
    const kind = isPendingOperation(reason) ? 'credential' : isTransientBusy(reason) ? 'busy' : null
    return kind === null ? null : { kind, code: reasonCode(reason), message: errorMessage(reason, fallback) }
  }
  function failMutation(failure: IpcError): MutationResult {
    const wait = waitFor(failure, failure.message)
    return wait === null ? { kind: 'failure', code: failure.code, message: message(failure) } : wait
  }
  function mutationKey(operation: IssueTrackerOperation, subject: string, owner: string | null): string {
    const resource = operation === 'save-prefixes' || operation === 'remove-prefixes' ? 'prefixes' : 'connection'
    return JSON.stringify([resource, owner, subject])
  }
  function dropWaiting(key: string): WaitingMutation | undefined {
    const entry = waiting.get(key)
    if (entry === undefined) return undefined
    if (entry.timer !== null) clearTimeout(entry.timer)
    waiting.delete(key)
    deferredCredentialReplay.delete(key)
    useBackgroundTasksStore().abandon(entry.taskId)
    return entry
  }
  function drainDeferredCredentialReplay(): void {
    if (pending.value) return
    for (const key of [...deferredCredentialReplay]) {
      if (pending.value) return
      deferredCredentialReplay.delete(key)
      if (waiting.get(key)?.wait.kind !== 'credential') continue
      void replay(key)
    }
  }
  function supersedePrefixMutations(connectionId: string): void {
    for (const [key, active] of activeEpochs) {
      if (active.subject !== connectionId
        || (active.operation !== 'save-prefixes' && active.operation !== 'remove-prefixes')) continue
      activeEpochs.delete(key)
      dropWaiting(key)
    }
  }
  function scheduleReplay(key: string, entry: WaitingMutation): void {
    entry.timer = entry.wait.kind === 'busy'
      ? setTimeout(() => { entry.timer = null; void replay(key) }, ISSUE_TRACKER_MUTATION_REPLAY.delayMs)
      : null
  }
  async function replay(key: string): Promise<void> {
    const entry = waiting.get(key)
    if (entry === undefined || runningReplays.has(key)) return
    if (pending.value) {
      if (entry.wait.kind === 'credential') deferredCredentialReplay.add(key)
      else scheduleReplay(key, entry)
      return
    }
    runningReplays.add(key)
    try { await mutate(entry.operation, entry.subject, entry.action, entry.binding, entry) }
    finally { runningReplays.delete(key) }
  }
  async function replayCredentialWaiting(): Promise<void> {
    for (const [key, entry] of [...waiting]) {
      if (entry.wait.kind !== 'credential') continue
      if (pending.value) deferredCredentialReplay.add(key)
      else await replay(key)
    }
  }
  function settleWaiting(operation: IssueTrackerOperation, subject: string, owner: string | null,
    binding: boolean, action: MutationAction, result: MutationResult, previous: WaitingMutation | null,
    epoch: number, visible: boolean): void {
    const key = mutationKey(operation, subject, binding ? owner : null)
    if (result === null) {
      const entry = waiting.get(key)
      if (entry !== undefined) {
        useBackgroundTasksStore().settle(entry.taskId)
        waiting.delete(key)
        deferredCredentialReplay.delete(key)
      }
      return
    }
    if (result.kind === 'failure') {
      dropWaiting(key)
      return
    }
    const wait = result
    const busyResponses = (previous?.busyResponses ?? 0) + (wait.kind === 'busy' ? 1 : 0)
    if (wait.kind === 'busy' && busyResponses > ISSUE_TRACKER_MUTATION_REPLAY.maxReplays) {
      dropWaiting(key)
      publishIssueTrackerFailure(operation, wait.code, message({ code: wait.code, message: wait.message }), subject,
        owner, visible, true)
      return
    }
    const tasks = useBackgroundTasksStore()
    let taskId = previous?.taskId
    if (taskId === undefined) {
      taskId = tasks.begin({ kind: wait.kind === 'credential' ? 'credential-approval' : 'issue-tracker-mutation',
        phase: 'queued', repoPath: binding ? owner : null, subject, identityKey: key })
      tasks.reveal(taskId)
    }
    const entry: WaitingMutation = { operation, subject, action, binding, owner, wait, busyResponses, epoch, taskId, timer: null }
    waiting.set(key, entry)
    scheduleReplay(key, entry)
  }
  async function mutate(operation: IssueTrackerOperation, subject: string, action: MutationAction,
    binding: boolean, previous: WaitingMutation | null = null): Promise<void> {
    if (pending.value) return
    if (operation === 'disconnect') supersedePrefixMutations(subject)
    const owner = previous?.owner ?? repoPath.value
    const key = mutationKey(operation, subject, binding ? owner : null)
    if (previous === null) dropWaiting(key)
    const epoch = previous?.epoch ?? ++nextEpoch
    activeEpochs.set(key, { epoch, operation, subject })
    const background = previous !== null && binding && owner !== repoPath.value
    const token = background ? mutation : ++mutation
    const isValid = () => activeEpochs.get(key)?.epoch === epoch
    const isCurrent = () => isValid() && !background && token === mutation && (!binding || owner === repoPath.value)
    if (!background) {
      bindingMutation = binding
      pending.value = true; error.value = null; notice.value = null; invalidate(); request += 1
    }
    let result: MutationResult = null
    try { result = await action(isCurrent) }
    catch (reason: unknown) {
      const wait = waitFor(reason, copy.failed)
      result = wait === null
        ? { kind: 'failure', code: reasonCode(reason), message: errorMessage(reason, copy.failed) } : wait
    }
    finally {
      if (isValid()) {
        const visible = isCurrent()
        if (result?.kind === 'failure') publishIssueTrackerFailure(operation, result.code, result.message,
          subject, owner, visible)
        else if (result === null) dismissIssueTrackerFailure(operation, subject, owner)
        settleWaiting(operation, subject, owner, binding, action, result, previous, epoch, visible)
        const shouldReload = result === null || result.kind === 'failure'
        if (visible) {
          const actionError = error.value
          if (shouldReload) await load()
          if (isCurrent()) {
            if (actionError !== null) error.value = actionError
            revision.value += 1; pending.value = false; bindingMutation = false
            drainDeferredCredentialReplay()
          }
        } else if (shouldReload && binding && owner === repoPath.value && !pending.value) void load()
        if (!waiting.has(key) && isValid()) activeEpochs.delete(key)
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
      if (!isCurrent()) return null
      if (result.status === 'error') return failMutation(result.error)
      if (result.data.kind === 'partial') { recovery.value = result.data; reportPartial(result.data); return null }
      if (recovery.value?.connection.connectionId === connection.connectionId) recovery.value = null
      notice.value = copy.connected
      dismissIssueTrackerFailure('connect', connection.connectionId)
      useMessagesStore().dismissKey(`issue-tracker:partial:${connection.connectionId}`)
      return null
    }, false)
  }
  async function disconnect(connection: TrackerConnection): Promise<void> {
    await mutate('disconnect', connection.connectionId, async isCurrent => {
      const result = await retryTransientRead(() => commands.disconnectIssueTracker(connection))
      if (!isCurrent()) return null
      if (result.status === 'error') return failMutation(result.error)
      if (recovery.value?.connection.connectionId === connection.connectionId) recovery.value = null
      notice.value = copy.disconnected
      dismissIssueTrackerFailure('disconnect', connection.connectionId)
      useMessagesStore().dismissKey(`issue-tracker:partial:${connection.connectionId}`)
      return null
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
      if (result.status === 'error') return failMutation(result.error)
      if (!isCurrent()) return null
      notice.value = copy.bound
      dismissIssueTrackerFailure('save-prefixes', connectionId)
      return null
    }, true)
  }
  async function removePrefixes(connectionId: string): Promise<void> {
    const path = repoPath.value
    if (path === null) return
    await mutate('remove-prefixes', connectionId, async isCurrent => {
      const result = await retryTransientRead(() => commands.removeIssueTrackerBinding(path, connectionId))
      if (result.status === 'error') return failMutation(result.error)
      if (!isCurrent()) return null
      notice.value = copy.unbound
      dismissIssueTrackerFailure('remove-prefixes', connectionId)
      return null
    }, true)
  }
  return { repoPath, connections, bindings, lookupFailures, recovery, loading, pending, credentialWaiting, error, bindingFailure, notice, revision,
    setRepository, load, listConnections, connect, disconnect, savePrefixes, removePrefixes, replayCredentialWaiting }
})
