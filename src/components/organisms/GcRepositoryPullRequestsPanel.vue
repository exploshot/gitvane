<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCredentialWaitingState from '@/components/molecules/GcCredentialWaitingState.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPullRequestRow from '@/components/molecules/GcPullRequestRow.vue'
import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import { retryCredentialStore } from '@/api/credentialStore'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import GcPullRequestDashboard from '@/components/organisms/GcPullRequestDashboard.vue'
import {
  cachedProviderMapping, invalidateProviderMapping, providerMappingDue,
  providerMappingInvalidationRevision, providerMappingKey, PROVIDER_REPOSITORY_REVALIDATION_TTL_MS,
  revalidateProviderMapping,
} from '@/composables/providerRepositoryMappingCache'
import type { ProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { resolveRepositoryProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { PROVIDER_RESOLUTION_TASK_IDENTITY, PROVIDER_REVALIDATION_TASK_IDENTITY, REPOSITORY_PULL_REQUESTS_PANEL_COPY as COPY } from '@/constants/repositoryPullRequestsPanel'
import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_MIN_BRANCHES } from '@/constants/localPullRequests'
import { REMOTE_SESSION_ERROR_CODES, REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_SESSION_ERROR_CODE, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'
import { useProvidersStore } from '@/stores/providers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ProviderRepository, StaleRemoteUrl } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null }>()
const repository = useRepositoryStore()
const backgroundTasks = useBackgroundTasksStore()
const shell = useShellStore()
const workspace = useWorkspaceStore()
const localPullRequests = useLocalPullRequestsStore()
const createLocalOpen = ref(false)
const canCreateLocal = computed(() => repository.localBranches.length >= LOCAL_PULL_REQUEST_MIN_BRANCHES)
function refreshLocal(): void {
  if (props.repoPath !== null) void localPullRequests.load(props.repoPath)
}
function openLocal(id: string, title: string): void {
  const repoPath = props.repoPath
  if (repoPath === null) return
  workspace.openLocalReviewTab({ repoPath, localPullRequestId: id }, title)
  shell.navigate({ view: 'review', surface: shell.repositorySurface })
}
const remoteSignature = (): string | null => repository.remoteEntriesLoaded
  ? JSON.stringify(repository.remoteEntries.map(remote => [remote.name, remote.sanitizedUrl])) : null

type PanelState =
  | { kind: 'loading' }
  | Exclude<RepositoryProviderLink, { kind: 'connected' }>
  | Extract<ProviderMapping, { kind: 'unavailable' }>
  | { kind: 'resolved'; repository: ProviderRepository; staleRemoteUrl?: StaleRemoteUrl | null }

const snapshot = ref<{ repoPath: string | null; state: PanelState }>({ repoPath: props.repoPath, state: { kind: 'loading' } })
const state = computed<PanelState>(() => {
  if (snapshot.value.repoPath === props.repoPath) return snapshot.value.state
  if (props.repoPath === null) return { kind: 'unavailable', scope: 'repository', message: COPY.noRepository }
  return { kind: 'loading' }
})
backgroundTasks.observeNotices(() => state.value.kind === 'resolved' ? state.value.staleRemoteUrl : null, stale => {
  if (stale === null || stale === undefined || props.repoPath === null) return []
  return [{ kind: 'warning', start: { kind: 'component-progress', repoPath: props.repoPath,
    subject: COPY.heading, identityKey: 'stale-remote-url' },
  message: COPY.staleRemoteUrl(stale.remoteFullPath, stale.currentFullPath) }]
})
const revalidating = ref(false)
function mappingFailure(reason: unknown): PanelState {
  if (ipcErrorCode(reason) === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
    return { kind: 'credentialStoreUnavailable', message: CREDENTIAL_STORE_COPY.unavailable, code: CREDENTIAL_STORE_UNAVAILABLE_CODE }
  }
  if (typeof reason === 'object' && reason !== null && 'code' in reason
    && reason.code === REPOSITORY_SESSION_ERROR_CODE) {
    return { kind: 'authorization', message: REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session }
  }
  return classifyProviderRepositoryError(reason) === 'unavailable'
    ? { kind: 'notLinked', reason: 'unavailable' }
    : { kind: 'error', message: errorMessage(reason, COPY.errorHeading) }
}
useStoreStatusTask({ kind: 'component-progress', active: () => state.value.kind === 'loading' && props.repoPath !== null,
  repoPath: () => props.repoPath, subject: () => COPY.heading, identityKey: () => PROVIDER_RESOLUTION_TASK_IDENTITY, toast: false,
  failure: () => state.value.kind === 'error' || state.value.kind === 'unavailable' || state.value.kind === 'authorization' ? state.value.message : null,
  cancelled: () => state.value.kind === 'credentialStoreUnavailable' })
useStoreStatusTask({ kind: 'component-progress', active: () => revalidating.value,
  repoPath: () => props.repoPath, subject: () => COPY.heading, identityKey: () => PROVIDER_REVALIDATION_TASK_IDENTITY, toast: false,
  failure: () => state.value.kind === 'unavailable' || state.value.kind === 'authorization' ? state.value.message : null,
  cancelled: () => state.value.kind === 'credentialStoreUnavailable' })
let generation = 0
let expiryTimer: ReturnType<typeof setTimeout> | null = null

function clearExpiryTimer(): void {
  if (expiryTimer !== null) clearTimeout(expiryTimer)
  expiryTimer = null
}

function repositoryIdentity(repoPath: string): string | null {
  return repository.repoPath === repoPath && repository.loadState === 'ready' && repository.activeTabId !== null
    ? JSON.stringify([repoPath, repository.activeTabId, repository.loadGeneration]) : null
}

function scheduleExpiry(repoPath: string, identity: string, key: string, signature: string | null): void {
  const entry = cachedProviderMapping(repoPath, identity, key, signature)
  if (entry === null || entry.value.kind !== 'resolved') return
  const delay = Math.max(0, entry.checkedAt + PROVIDER_REPOSITORY_REVALIDATION_TTL_MS - Date.now())
  expiryTimer = setTimeout(() => {
    expiryTimer = null
    if (props.repoPath === repoPath) void load(repoPath)
  }, delay)
}

function showState(repoPath: string | null, value: PanelState): void {
  snapshot.value = { repoPath, state: value }
  if (value.kind === 'credentialStoreUnavailable') useProvidersStore().reportProviderCredentialUnavailable()
  if (repoPath !== null && value.kind === 'notLinked') backgroundTasks.warn({ kind: 'component-progress',
    repoPath, subject: COPY.notLinkedHeading, identityKey: value.reason }, COPY.notLinkedReason[value.reason])
}

function showMapping(repoPath: string, value: ProviderMapping): void {
  showState(repoPath, value.kind === 'resolved'
    ? { kind: 'resolved', repository: value.mapped.repository, staleRemoteUrl: value.mapped.staleRemoteUrl }
    : value)
}

async function load(repoPath: string | null): Promise<void> {
  const owner = ++generation
  clearExpiryTimer()
  revalidating.value = false
  if (repoPath === null) { showState(repoPath, { kind: 'unavailable', scope: 'repository', message: COPY.noRepository }); return }
  const identity = repositoryIdentity(repoPath)
  if (identity === null || (repository.refreshState === 'error'
    && repository.refreshError !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code))) {
    invalidateProviderMapping(repoPath, false)
    const error = repository.refreshError ?? repository.error
    const remoteSession = error !== null && (REMOTE_SESSION_ERROR_CODES.has(error.code)
      || error.code === REMOTE_SESSION_UNAVAILABLE_ERROR_CODE)
    showState(repoPath, repository.repoPath === repoPath && repository.loadState === 'loading'
      ? { kind: 'loading' }
      : repository.error?.code === REPOSITORY_SESSION_ERROR_CODE || repository.refreshError?.code === REPOSITORY_SESSION_ERROR_CODE
        ? { kind: 'authorization', message: REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session }
        : remoteSession
          ? { kind: 'unavailable', scope: 'remoteSession', message: COPY.remoteSessionUnavailable }
          : { kind: 'unavailable', scope: 'repository', message: COPY.repositoryUnavailable })
    return
  }
  const signature = remoteSignature()
  const warm = cachedProviderMapping(repoPath, identity, undefined, signature)
  if (warm !== null) showMapping(repoPath, warm.value)
  else showState(repoPath, { kind: 'loading' })
  let link: RepositoryProviderLink
  try {
    link = await resolveRepositoryProviderLink(repoPath)
  } catch (reason: unknown) {
    if (owner === generation) showState(repoPath, mappingFailure(reason))
    return
  }
  if (owner !== generation || repositoryIdentity(repoPath) !== identity) return
  if (link.kind !== 'connected') {
    if (warm !== null) invalidateProviderMapping(repoPath, false)
    showState(repoPath, link)
    return
  }
  const key = providerMappingKey(link.connectionId, link.repository, link.linkedRemoteId)
  const cached = cachedProviderMapping(repoPath, identity, key, signature)
  if (cached !== null) {
    showMapping(repoPath, cached.value)
    if (!providerMappingDue(repoPath, identity, key, signature)) {
      scheduleExpiry(repoPath, identity, key, signature)
      return
    }
    revalidating.value = true
  } else if (warm !== null) {
    showState(repoPath, { kind: 'loading' })
    invalidateProviderMapping(repoPath, false)
  }
  const value = await revalidateProviderMapping(repoPath, identity, key, link.connectionId, link.repository, link.linkedRemoteId, signature)
  if (owner !== generation || repositoryIdentity(repoPath) !== identity) return
  if (cachedProviderMapping(repoPath, identity, key, signature) !== null) {
    showMapping(repoPath, value)
    scheduleExpiry(repoPath, identity, key, signature)
  }
  revalidating.value = false
}

useCredentialStoreFocusRetry(() => state.value.kind === 'credentialStoreUnavailable', () => load(props.repoPath))
watch(() => [props.repoPath, repository.repoPath, repository.loadState, repository.refreshState,
  repository.refreshError?.code, repository.activeTabId, repository.loadGeneration, remoteSignature()] as const,
([repoPath]) => { void load(repoPath) }, { immediate: true, flush: 'post' })
watch(providerMappingInvalidationRevision, () => {
  if (props.repoPath !== null) void load(props.repoPath)
})
watch(() => [state.value.kind, props.repoPath] as const, ([kind, repoPath]) => {
  createLocalOpen.value = false
  if (kind === 'noProvider' && repoPath !== null) localPullRequests.selectRepository(repoPath)
}, { immediate: true })
onUnmounted(() => { generation += 1; clearExpiryTimer() })
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col" :data-pr-panel-state="state.kind">
    <template v-if="state.kind === 'resolved'">
      <GcPullRequestDashboard :repository="state.repository" :repo-path="repoPath" />
    </template>
    <GcSurface v-else-if="state.kind === 'noProvider'" variant="island" class="flex min-h-0 flex-1 flex-col" data-ui="pr-panel.local">
      <div class="flex items-center justify-between gap-gc-8 p-gc-12">
        <span>{{ LOCAL_PULL_REQUEST_COPY.title }}</span>
        <div class="flex items-center gap-gc-8">
          <GcButton data-ui="pr-panel.refresh-local" @click="refreshLocal">{{ LOCAL_PULL_REQUEST_COPY.refresh }}</GcButton>
          <GcButton data-ui="pr-panel.create-local" :disabled="!canCreateLocal"
          :title="canCreateLocal ? undefined : LOCAL_PULL_REQUEST_COPY.noBranches"
          @click="createLocalOpen = true">{{ LOCAL_PULL_REQUEST_COPY.create }}</GcButton>
        </div>
      </div>
      <GcEmptyState v-if="localPullRequests.repoPath === repoPath && localPullRequests.records.length === 0"
        icon="pullRequests" :line="localPullRequests.loaded ? LOCAL_PULL_REQUEST_COPY.empty : LOCAL_PULL_REQUEST_COPY.refreshToLoad" />
      <ul v-else-if="localPullRequests.repoPath === repoPath" class="min-h-0 flex-1 overflow-y-auto">
        <li v-for="record in localPullRequests.records" :key="record.id">
          <GcPullRequestRow :local="record" @open="openLocal(record.id, record.title)" />
        </li>
      </ul>
      <GcLocalPullRequests :open="createLocalOpen" @close="createLocalOpen = false" />
    </GcSurface>
    <GcEmptyState v-else-if="state.kind === 'notLinked'" icon="pullRequests" :line="COPY.notLinkedHeading" />
    <GcEmptyState v-else-if="state.kind === 'ambiguousRepositories'" icon="pullRequests" :line="COPY.ambiguousHeading" :detail="`${COPY.ambiguousRepositoriesDetail}${state.candidates.map(candidate => candidate.fullPath).join(COPY.ambiguousListSeparator)}`" />
    <GcSurface variant="island" v-else-if="state.kind === 'credentialStoreUnavailable'" class="flex min-h-0 flex-1 flex-col" data-ui="pr-panel.card">
      <GcCredentialWaitingState data-ui="pr-panel.credential-store-unavailable" show-account-settings
        @retry="retryCredentialStore(async () => { await useProvidersStore().loadAccounts(); await load(repoPath) })"
        @open-settings="shell.openSettings('accounts')" />
    </GcSurface>
    <GcEmptyState v-else-if="state.kind === 'unavailable' && repoPath === null" icon="pullRequests" :line="COPY.noRepository" />
    <div v-else-if="state.kind === 'unavailable' || state.kind === 'authorization' || state.kind === 'error'" />
  </div>
</template>
