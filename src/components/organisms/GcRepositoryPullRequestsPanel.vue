<script setup lang="ts">
import { ref, watch } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcPullRequestDashboard from '@/components/organisms/GcPullRequestDashboard.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { resolveRepositoryProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY as COPY } from '@/constants/repositoryPullRequestsPanel'
import { commands } from '@/types/generated/bindings'
import type { IpcError, MappedProviderRepository, ProviderRepository, Result, StaleRemoteUrl } from '@/types/generated/bindings'
import { errorMessage } from '@/utils/ipcError'

const props = defineProps<{ repoPath: string | null }>()

type PanelState =
  | { kind: 'loading' }
  | Exclude<RepositoryProviderLink, { kind: 'connected' }>
  | { kind: 'unavailable'; message: string }
  | { kind: 'resolved'; repository: ProviderRepository; staleRemoteUrl?: StaleRemoteUrl | null }

const state = ref<PanelState>({ kind: 'loading' })
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.kind === 'loading' && props.repoPath !== null,
  repoPath: () => props.repoPath, subject: () => COPY.loading,
  failure: () => state.value.kind === 'error' || state.value.kind === 'unavailable' ? state.value.message : null })
let generation = 0

async function load(repoPath: string | null): Promise<void> {
  const owner = ++generation
  if (repoPath === null) { state.value = { kind: 'notLinked', reason: 'noRepository' }; return }
  state.value = { kind: 'loading' }
  let link: RepositoryProviderLink
  try {
    link = await resolveRepositoryProviderLink(repoPath)
  } catch (reason: unknown) {
    if (owner === generation) state.value = { kind: 'error', message: errorMessage(reason, COPY.errorHeading) }
    return
  }
  if (owner !== generation) return
  if (link.kind !== 'connected') { state.value = link; return }
  let result: Result<MappedProviderRepository, IpcError>
  try {
    result = await commands.mapLinkedProviderRepository(link.connectionId, link.repository.providerAccountId, link.repository.fullPath, link.linkedRemoteId ?? null)
  } catch (reason: unknown) {
    if (owner === generation) state.value = { kind: 'unavailable', message: errorMessage(reason, COPY.unavailableHeading) }
    return
  }
  if (owner !== generation) return
  state.value = result.status === 'error' ? { kind: 'unavailable', message: result.error.message } : { kind: 'resolved', repository: result.data.repository, staleRemoteUrl: result.data.staleRemoteUrl }
}

watch(() => props.repoPath, path => { void load(path) }, { immediate: true })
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
    <GcEmptyState v-else-if="state.kind === 'unavailable'" icon="pullRequests" :line="COPY.unavailableHeading" :detail="state.message" />
    <GcEmptyState v-else-if="state.kind === 'error'" icon="pullRequests" :line="COPY.errorHeading" :detail="state.message" />
  </div>
</template>
