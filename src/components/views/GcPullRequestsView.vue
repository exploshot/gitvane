<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'

import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcProviderConnectionForm from '@/components/organisms/GcProviderConnectionForm.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderConnectRequest, ProviderChangeRequest } from '@/types/generated/bindings'

const providers = useProvidersStore()
const showConnect = ref(false)
const repositoryPath = ref('')
const reviewPanel = ref<InstanceType<typeof GcProviderReview> | null>(null)

onMounted(() => { void providers.loadAccounts() })

watch(() => providers.signIn?.state, (state) => { if (state === 'connected') showConnect.value = false })

async function connect(request: ProviderConnectRequest): Promise<void> {
  if (await providers.connect(request)) showConnect.value = false
}
function toggleConnect(): void {
  showConnect.value = !showConnect.value
  if (!showConnect.value) void providers.cancelSignIn()
}
function openReview(request: ProviderChangeRequest): void {
  const repository = providers.repository
  if (!repository) return
  useWorkspaceStore().openReviewTab({ connectionId: repository.connectionId, remoteId: repository.remoteId,
    fullPath: repository.fullPath, number: request.number }, `#${request.number} ${request.title}`)
  useShellStore().navigate({ view: 'review', surface: useShellStore().repositorySurface })
}
function selectAccount(event: Event): void {
  if (event.target instanceof HTMLSelectElement) void providers.selectAccount(event.target.value)
}
function selectRepository(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const id = event.target.value
  const repository = providers.repositories.find((repository) => repository.remoteId === id)
  if (repository) void providers.selectRepository(repository)
}
</script>

<template>
  <div class="provider-workspace">
    <GcWorkspaceToolbar class="provider-title"><h1>{{ providers.review ? `#${providers.review.request.number} ${providers.review.request.title}` : copy.title }}</h1><span v-if="providers.review" class="provider-branches">{{ providers.review.request.sourceBranch }} → {{ providers.review.request.targetBranch }}</span><div v-if="providers.review" class="provider-review-actions"><GcButton @click="reviewPanel?.showSection('checks')">{{ copy.checks }}</GcButton><GcButton @click="reviewPanel?.showSection('comments')">{{ copy.comments }}</GcButton><GcButton @click="reviewPanel?.focusReview()">{{ copy.review }}</GcButton></div><GcButton v-else-if="providers.accounts.length" :disabled="providers.submitting" @click="toggleConnect">{{ showConnect ? copy.closeConnect : copy.addAccount }}</GcButton></GcWorkspaceToolbar>
    <div class="provider-content">
    <div v-if="providers.error" class="provider-error" role="alert">{{ providers.error }}</div>
    <p v-if="providers.accountsLoading" class="provider-loading" role="status" data-ui="provider.accounts-loading">{{ copy.restoringAccounts }}</p>
    <section v-if="providers.unavailable.length" class="provider-error" role="alert">
      <h2>{{ copy.unavailableAccount }}</h2>
      <div v-for="entry in providers.unavailable" :key="entry.connectionId">
        <p>{{ entry.connectionId }}: {{ entry.detail }}</p>
        <GcButton v-if="entry.canDisconnect" :disabled="providers.busy || providers.submitting" @click="providers.disconnect(entry.connectionId)">{{ copy.disconnect }}</GcButton>
      </div>
      <GcButton :disabled="providers.busy || providers.submitting" @click="providers.loadAccounts()">{{ copy.retryAccounts }}</GcButton>
    </section>
    <GcCard v-if="!providers.accounts.length || showConnect">
      <p v-if="!providers.accounts.length && !providers.accountsLoading" class="provider-intro">{{ copy.noAccounts }}</p>
      <GcProviderConnectionForm :busy="providers.connecting" @connect="connect" />
    </GcCard>
    <template v-if="providers.accounts.length">
      <GcCard class="provider-selection">
        <label>{{ copy.account }}<select :value="providers.accountId ?? ''" :disabled="providers.submitting" @change="selectAccount"><option v-for="account in providers.accounts" :key="account.connectionId" :value="account.connectionId">{{ account.login }} · {{ account.webOrigin }}</option></select></label>
        <GcButton :disabled="providers.busy || providers.submitting" @click="providers.disconnect()">{{ copy.disconnect }}</GcButton>
        <label>{{ copy.repository }}<select :value="providers.repository?.remoteId ?? ''" :disabled="providers.busy || providers.submitting" @change="selectRepository"><option value="" disabled>{{ copy.chooseRepository }}</option><option v-for="repository in providers.repositories" :key="repository.remoteId" :value="repository.remoteId">{{ repository.fullPath }}</option></select></label>
        <GcButton v-if="providers.repositoryCursor" :disabled="providers.busy" @click="providers.loadRepositories(true)">{{ copy.moreRepositories }}</GcButton>
        <form class="provider-map" @submit.prevent="providers.mapRepository(repositoryPath.trim())">
          <label>{{ copy.repositoryPath }}<input v-model="repositoryPath" :placeholder="copy.repositoryExample" :disabled="providers.busy || providers.submitting" spellcheck="false"></label>
          <GcButton :disabled="providers.busy || providers.submitting || !repositoryPath.trim()" @click="providers.mapRepository(repositoryPath.trim())">{{ copy.map }}</GcButton>
        </form>
      </GcCard>
      <p v-if="providers.busy" class="provider-loading" role="status">{{ copy.loading }}</p>
      <GcCard v-if="providers.review && providers.account">
        <GcProviderReview ref="reviewPanel" :detail="providers.review" :draft="providers.draftBody" :action="providers.action" :kind="providers.account.kind" :busy="providers.busy" :submitting="providers.submitting" :receipt="providers.receipt"
          @draft="providers.setDraft" @action="providers.action = $event" @more="providers.loadMore" @submit="providers.submit" @back="providers.closeReview" @refresh="providers.loadReview(providers.review.request.number)" />
      </GcCard>
      <GcCard v-else-if="providers.repository" class="provider-requests">
        <header><h2>{{ providers.repository.fullPath }}</h2><GcButton :disabled="providers.busy" @click="providers.loadRequests()">{{ copy.refresh }}</GcButton></header>
        <button v-for="request in providers.requests" :key="request.id" type="button" class="provider-request" :disabled="providers.busy" @click="openReview(request)">
          <span class="provider-request-number">#{{ request.number }}</span><div><strong>{{ request.title }}</strong><p>{{ request.author }} · {{ request.sourceBranch }} → {{ request.targetBranch }}</p></div><span v-if="request.draft" class="provider-request-draft">{{ copy.draft }}</span>
        </button>
        <p v-if="!providers.requests.length && !providers.busy && !providers.error" class="provider-empty">{{ copy.noRequests }}</p>
        <GcButton v-if="providers.requestCursor" :disabled="providers.busy" class="provider-more" @click="providers.loadRequests(true)">{{ copy.more }}</GcButton>
      </GcCard>
      <GcCard v-else-if="!providers.busy"><p class="provider-empty">{{ copy.noRepository }}</p></GcCard>
    </template>
    </div>
  </div>
</template>

<style scoped>
.provider-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: var(--gc-island-gap); }
.provider-review-actions { display: flex; flex: none; gap: var(--gc-size-6); margin-left: auto; }
.provider-content { display: flex; flex-direction: column; gap: var(--gc-island-gap); min-height: 0; overflow: auto; }
.provider-title h1 { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-13); }
.provider-branches { color: var(--gc-tx2); font-size: var(--gc-size-12); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.provider-title { display: flex; align-items: center; justify-content: space-between; gap: 14px; }
h1 { font-size: 20px; font-weight: 650; }
.provider-intro { padding: 24px 24px 0; color: var(--gc-tx3); font-size: 13px; }
.provider-error { border: 1px solid var(--gc-bd); border-left: 3px solid var(--gc-ac); border-radius: 8px; padding: 12px 16px; font-size: 13px; overflow-wrap: anywhere; }
.provider-selection { display: flex; align-items: flex-end; gap: 12px; padding: 18px; flex-wrap: wrap; }
label { display: grid; gap: 6px; font-size: 12px; min-width: 180px; }
select, input { border: 1px solid var(--gc-bd); border-radius: 7px; background: var(--gc-panel); color: var(--gc-tx); padding: 8px 10px; min-width: 0; }
select { max-width: 420px; }
input:focus, select:focus { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.provider-map { display: flex; align-items: flex-end; gap: 10px; flex: 1 1 100%; }
.provider-map label { flex: 1; }
.provider-loading, .provider-empty { padding: 22px; color: var(--gc-tx3); font-size: 13px; }
.provider-loading { padding: 4px; }
.provider-requests { overflow: hidden; }
.provider-requests > header { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 16px 20px; border-bottom: 1px solid var(--gc-bd); }
h2 { font-size: 14px; font-weight: 650; }
.provider-request { display: flex; align-items: center; gap: 16px; padding: 18px 20px; width: 100%; text-align: left; border-bottom: 1px solid var(--gc-bd); }
.provider-request:hover { background: var(--gc-panel); }
.provider-request-number { color: var(--gc-tx3); font-size: 13px; }
.provider-request strong { font-size: 14px; font-weight: 600; }
.provider-request p { color: var(--gc-tx3); font-size: 12px; margin-top: 5px; }
.provider-request-draft { margin-left: auto; border: 1px solid var(--gc-bd); border-radius: 5px; padding: 3px 6px; font-size: 11px; color: var(--gc-tx3); }
.provider-more { margin: 14px 20px; }
</style>
