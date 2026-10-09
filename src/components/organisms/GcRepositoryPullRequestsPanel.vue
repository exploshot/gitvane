<script setup lang="ts">
import { ref, watch } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcPullRequestDashboard from '@/components/organisms/GcPullRequestDashboard.vue'
import {
  cachedProviderMapping, invalidateProviderMapping, providerMappingDue,
  providerMappingInvalidationRevision, providerMappingKey, revalidateProviderMapping,
} from '@/composables/providerRepositoryMappingCache'
import type { ProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { resolveRepositoryProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY as COPY } from '@/constants/repositoryPullRequestsPanel'
import { useRepositoryStore } from '@/stores/repository'
import type { ProviderRepository, StaleRemoteUrl } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null }>()
const repository = useRepositoryStore()
const remoteSignature = (): string | null => repository.remoteEntriesLoaded
  ? JSON.stringify(repository.remoteEntries.map(remote => [remote.name, remote.sanitizedUrl])) : null

type PanelState =
  | { kind: 'loading' }
  | Exclude<RepositoryProviderLink, { kind: 'connected' }>
  | Extract<ProviderMapping, { kind: 'unavailable' }>
  | { kind: 'resolved'; repository: ProviderRepository; staleRemoteUrl?: StaleRemoteUrl | null }

const state = ref<PanelState>({ kind: 'loading' })
const revalidating = ref(false)
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.kind === 'loading' && props.repoPath !== null,
  repoPath: () => props.repoPath, subject: () => COPY.loading,
  failure: () => state.value.kind === 'error' || state.value.kind === 'unavailable' ? state.value.message : null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => revalidating.value,
  repoPath: () => props.repoPath, subject: () => COPY.revalidating,
  failure: () => state.value.kind === 'unavailable' ? state.value.message : null })
let generation = 0

function showMapping(value: ProviderMapping): void {
  state.value = value.kind === 'resolved'
    ? { kind: 'resolved', repository: value.mapped.repository, staleRemoteUrl: value.mapped.staleRemoteUrl }
    : value
}

async function load(repoPath: string | null): Promise<void> {
  const owner = ++generation
  revalidating.value = false
  if (repoPath === null) { state.value = { kind: 'unavailable', scope: 'repository', message: COPY.noRepository }; return }
  const warm = cachedProviderMapping(repoPath, undefined, remoteSignature())
  if (warm !== null) showMapping(warm.value)
  else state.value = { kind: 'loading' }
  let link: RepositoryProviderLink
  try {
    link = await resolveRepositoryProviderLink(repoPath)
  } catch (reason: unknown) {
    if (owner === generation) state.value = { kind: 'error', message: errorMessage(reason, COPY.errorHeading) }
    return
  }
  if (owner !== generation) return
  if (link.kind !== 'connected') {
    if (warm !== null) invalidateProviderMapping(repoPath, false)
    state.value = link
    return
  }
  const key = providerMappingKey(link.connectionId, link.repository, link.linkedRemoteId)
  const signature = remoteSignature()
  const cached = cachedProviderMapping(repoPath, key, signature)
  if (cached !== null) {
    showMapping(cached.value)
    if (!providerMappingDue(repoPath, key, signature)) return
    revalidating.value = true
  } else if (warm !== null) {
    state.value = { kind: 'loading' }
    invalidateProviderMapping(repoPath, false)
  }
  const value = await revalidateProviderMapping(repoPath, key, link.connectionId, link.repository, link.linkedRemoteId, signature)
  if (owner !== generation) return
  revalidating.value = false
  if (cachedProviderMapping(repoPath, key, signature) !== null) showMapping(value)
}

watch(() => props.repoPath, path => { void load(path) }, { immediate: true })
watch(providerMappingInvalidationRevision, () => {
  if (props.repoPath !== null) void load(props.repoPath)
})
watch(() => [props.repoPath, remoteSignature()] as const,
  ([path, signature], [previousPath, previousSignature]) => {
    if (path !== null && path === previousPath && signature !== previousSignature) invalidateProviderMapping(path)
  })
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col" :data-pr-panel-state="state.kind">
    <template v-if="state.kind === 'resolved'">
      <p v-if="state.staleRemoteUrl" class="gc-settings-description px-gc-12 py-gc-8" role="status" data-pr-panel-stale-remote>{{ COPY.staleRemoteUrl(state.staleRemoteUrl.remoteFullPath, state.staleRemoteUrl.currentFullPath) }}</p>
      <GcPullRequestDashboard :repository="state.repository" :repo-path="repoPath" />
    </template>
    <div v-else-if="state.kind === 'loading'" role="status" aria-busy="true" :aria-label="COPY.loading" data-pr-panel-loading class="flex flex-col gap-gc-8 p-gc-16">
      <span v-for="row in COPY.loadingRows" :key="row" aria-hidden="true" class="h-gc-32 animate-pulse rounded-gc-6 bg-elev motion-reduce:animate-none" />
    </div>
    <GcEmptyState v-else-if="state.kind === 'notLinked'" icon="pullRequests" :line="COPY.notLinkedHeading" :detail="COPY.notLinkedReason[state.reason]" />
    <GcEmptyState v-else-if="state.kind === 'ambiguousRepositories'" icon="pullRequests" :line="COPY.ambiguousHeading" :detail="`${COPY.ambiguousRepositoriesDetail}${state.candidates.map(candidate => candidate.fullPath).join(COPY.ambiguousListSeparator)}`" />
    <GcEmptyState v-else-if="state.kind === 'unavailable'" icon="pullRequests" :line="state.scope === 'repository' ? COPY.repositoryUnavailableHeading : COPY.unavailableHeading" :detail="state.message" />
    <GcEmptyState v-else-if="state.kind === 'error'" icon="pullRequests" :line="COPY.errorHeading" :detail="state.message" />
  </div>
</template>
