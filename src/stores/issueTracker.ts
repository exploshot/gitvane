import { defineStore } from 'pinia'
import { ref, shallowRef } from 'vue'
import { issueReferences, sanitizeIssueBindings } from '@/composables/issueReferences'
import type { IssueBindingFailure } from '@/composables/issueReferences'
import { ISSUE_TRACKER_COPY as copy } from '@/constants/issueTracker'
import { errorMessage } from '@/utils/ipcError'
import { commands } from '@/api/ipcCommands'
import type { IpcError, RepositoryTrackerBinding, TrackerConnection, TrackerConnectOutcome, TrackerProjectLookupFailure } from '@/types/generated/bindings'

type PartialConnection = Extract<TrackerConnectOutcome, { kind: 'partial' }>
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
  let request = 0
  let mutation = 0
  let bindingMutation = false
  const message = (failure: IpcError) => `${failure.code}: ${failure.message}`
  function invalidate(): void { revision.value += 1; bindings.value = []; lookupFailures.value = [] }
  async function load(): Promise<void> {
    const token = ++request
    revision.value += 1
    const path = repoPath.value
    loading.value = true; error.value = null; bindingFailure.value = null; bindings.value = []; lookupFailures.value = []
    try {
      const [listed, configured] = await Promise.all([
        commands.listIssueTrackerConnections(),
        path === null ? Promise.resolve(null) : commands.getIssueTrackerBindings(path, false),
      ])
      if (token !== request) return
      if (listed.status === 'error') { error.value = message(listed.error); return }
      connections.value = listed.data
      if (configured?.status === 'error') { error.value = message(configured.error); return }
      const next = sanitizeIssueBindings(configured === null ? [] : configured.data.bindings)
      bindingFailure.value = next.failure
      bindings.value = next.bindings
      lookupFailures.value = configured === null ? [] : configured.data.lookupFailures
    } catch (reason: unknown) { if (token === request) error.value = errorMessage(reason, copy.unavailable) }
    finally { if (token === request) loading.value = false }
  }
  async function listConnections() {
    return commands.listIssueTrackerConnections()
  }
  function setRepository(path: string | null): void {
    const changed = repoPath.value !== path
    repoPath.value = path
    if (changed && bindingMutation) { mutation += 1; pending.value = false; bindingMutation = false }
    notice.value = null; invalidate(); void load()
  }
  async function mutate(action: (isCurrent: () => boolean) => Promise<void>, binding: boolean): Promise<void> {
    if (pending.value) return
    const owner = repoPath.value
    const token = ++mutation
    const isCurrent = () => token === mutation && (!binding || owner === repoPath.value)
    bindingMutation = binding
    pending.value = true; error.value = null; notice.value = null; invalidate(); request += 1
    try { await action(isCurrent) }
    catch (reason: unknown) { if (isCurrent()) error.value = errorMessage(reason, copy.failed) }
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
    if (recovery.value !== null && (recovery.value.connection.connectionId !== connection.connectionId || recovery.value.connection.baseUrl !== connection.baseUrl)) { error.value = copy.partial; return }
    await mutate(async isCurrent => {
      const result = connection.source === 'jira'
        ? await commands.connectJiraIssueTracker(connection, email, token)
        : await commands.connectIssueTracker(connection, token)
      if (!isCurrent()) return
      if (result.status === 'error') { error.value = message(result.error); return }
      if (result.data.kind === 'partial') { recovery.value = result.data; return }
      if (recovery.value?.connection.connectionId === connection.connectionId) recovery.value = null
      notice.value = copy.connected
    }, false)
  }
  async function disconnect(connection: TrackerConnection): Promise<void> {
    await mutate(async isCurrent => {
      const result = await commands.disconnectIssueTracker(connection)
      if (!isCurrent()) return
      if (result.status === 'error') { error.value = message(result.error); return }
      if (recovery.value?.connection.connectionId === connection.connectionId) recovery.value = null
      notice.value = copy.disconnected
    }, false)
  }
  async function savePrefixes(connectionId: string, prefixes: string[]): Promise<void> {
    const path = repoPath.value
    if (path === null) { error.value = copy.noRepository; return }
    const binding: RepositoryTrackerBinding = { repositoryPath: path, connectionId, prefixes }
    try {
      if (prefixes.length === 0 || new Set(prefixes).size !== prefixes.length) throw new RangeError(copy.invalidPrefixes)
      issueReferences('', [...bindings.value.filter(item => item.connectionId !== connectionId), binding])
    }
    catch { error.value = copy.invalidPrefixes; return }
    await mutate(async isCurrent => {
      const result = await commands.putIssueTrackerBinding(binding)
      if (!isCurrent()) return
      if (result.status === 'error') error.value = message(result.error)
      else notice.value = copy.bound
    }, true)
  }
  async function removePrefixes(connectionId: string): Promise<void> {
    const path = repoPath.value
    if (path === null) return
    await mutate(async isCurrent => {
      const result = await commands.removeIssueTrackerBinding(path, connectionId)
      if (!isCurrent()) return
      if (result.status === 'error') error.value = message(result.error)
      else notice.value = copy.unbound
    }, true)
  }
  return { repoPath, connections, bindings, lookupFailures, recovery, loading, pending, error, bindingFailure, notice, revision,
    setRepository, load, listConnections, connect, disconnect, savePrefixes, removePrefixes }
})
