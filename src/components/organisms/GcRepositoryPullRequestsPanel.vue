<script setup lang="ts">
import { ref, watch } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcPullRequestDashboard from '@/components/organisms/GcPullRequestDashboard.vue'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY as COPY } from '@/constants/repositoryPullRequestsPanel'
import type { NotLinkedReason } from '@/constants/repositoryPullRequestsPanel'
import { useProvidersStore } from '@/stores/providers'
import { commands } from '@/types/generated/bindings'
import type { LinkedProviderRepository, ProviderAccount, ProviderRepository } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()

const providers = useProvidersStore()

type PanelState =
  | { kind: 'loading' }
  | { kind: 'notLinked'; reason: NotLinkedReason }
  | { kind: 'ambiguousRepositories'; candidates: LinkedProviderRepository[] }
  | { kind: 'ambiguousAccounts'; accounts: ProviderAccount[] }
  | { kind: 'resolved'; repository: ProviderRepository }
  | { kind: 'error'; message: string }

const state = ref<PanelState>({ kind: 'loading' })
let generation = 0

function hostnameOf(origin: string): string | null {
  try {
    return new URL(origin).hostname
  } catch {
    return null
  }
}

async function resolveConnectedScope(linked: LinkedProviderRepository): Promise<PanelState> {
  await bootstrapProviderAccounts()
  const matches = providers.accounts.filter(account => hostnameOf(account.webOrigin) === linked.host)
  if (matches.length === 0) return { kind: 'notLinked', reason: 'unconnectedAccount' }
  if (matches.length > 1) return { kind: 'ambiguousAccounts', accounts: matches }
  const result = await commands.mapProviderRepository(matches[0].connectionId, linked.fullPath)
  if (result.status === 'error') return { kind: 'error', message: result.error.message }
  return { kind: 'resolved', repository: result.data }
}

async function load(repoPath: string | null): Promise<void> {
  const owner = ++generation
  if (repoPath === null) { state.value = { kind: 'notLinked', reason: 'noRepository' }; return }
  state.value = { kind: 'loading' }
  const outcome = await commands.resolveRepositoryProviderLink(repoPath)
  if (owner !== generation) return
  if (outcome.status === 'error') { state.value = { kind: 'error', message: outcome.error.message }; return }
  const resolution = outcome.data.resolution
  switch (resolution.kind) {
    case 'noRemote': state.value = { kind: 'notLinked', reason: 'noRemote' }; return
    case 'unrecognizedRemotes': state.value = { kind: 'notLinked', reason: 'unrecognizedRemotes' }; return
    case 'unconnectedHost': state.value = { kind: 'notLinked', reason: 'unconnectedHost' }; return
    case 'ambiguous': state.value = { kind: 'ambiguousRepositories', candidates: resolution.candidates }; return
    // see NGG-347: a single candidate with no cached provider-repository row
    // to confirm it never joins the resolved arm below.
    case 'unverified': state.value = { kind: 'notLinked', reason: 'unverifiedCandidate' }; return
    // see NGG-330 review: both only arise after the same cache confirmation
    // as `resolved` (repository_provider_link_commands.rs:196-199,113-119);
    // the conflict is local link bookkeeping, not remote identity.
    case 'resolved':
    case 'alreadyLinkedElsewhere':
    case 'providerRepositoryAlreadyLinked': {
      const next = await resolveConnectedScope(resolution.repository)
      if (owner !== generation) return
      state.value = next
      return
    }
  }
}

watch(() => props.repoPath, path => { void load(path) }, { immediate: true })
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col" :data-pr-panel-state="state.kind">
    <GcPullRequestDashboard v-if="state.kind === 'resolved'" :repository="state.repository" />
    <GcEmptyState v-else-if="state.kind === 'loading'" icon="pullRequests" :line="COPY.loading" />
    <GcEmptyState v-else-if="state.kind === 'notLinked'" icon="pullRequests" :line="COPY.notLinkedHeading" :detail="COPY.notLinkedReason[state.reason]" />
    <GcEmptyState v-else-if="state.kind === 'ambiguousRepositories'" icon="pullRequests" :line="COPY.ambiguousHeading" :detail="`${COPY.ambiguousRepositoriesDetail}${state.candidates.map(candidate => candidate.fullPath).join(COPY.ambiguousListSeparator)}`" />
    <GcEmptyState v-else-if="state.kind === 'ambiguousAccounts'" icon="pullRequests" :line="COPY.ambiguousHeading" :detail="`${COPY.ambiguousAccountsDetail}${state.accounts.map(account => account.login).join(COPY.ambiguousListSeparator)}`" />
    <GcEmptyState v-else-if="state.kind === 'error'" icon="pullRequests" :line="COPY.errorHeading" :detail="state.message" />
  </div>
</template>
