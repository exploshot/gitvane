<script setup lang="ts">
import { isCredentialPending } from '@/utils/transientErrors'
import { computed, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcProgrammeApprovalControl from '@/components/organisms/GcProgrammeApprovalControl.vue'
import GcPullRequestInbox from '@/components/organisms/GcPullRequestInbox.vue'
import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import GcPageTemplate from '@/components/templates/GcPageTemplate.vue'
import GcProgrammeView from '@/components/views/GcProgrammeView.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { PR_INBOX_COPY } from '@/constants/pullRequestInbox'
import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_MIN_BRANCHES } from '@/constants/localPullRequests'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useRepositoryStore } from '@/stores/repository'
import { useProvidersStore } from '@/stores/providers'
import { useProgrammeStore } from '@/stores/programme'

const providers = useProvidersStore()
const repository = useRepositoryStore()
const localPullRequests = useLocalPullRequestsStore()
const inbox = usePullRequestInboxStore()
const createOpen = ref(false)
const programmeSelected = ref(false)
const programme = useProgrammeStore()
const refreshing = computed(() => inbox.syncing
  || (programmeSelected.value && (programme.loading || programme.listing || programme.pending)))
const canCreate = computed(() => repository.repoPath !== null && repository.localBranches.length >= LOCAL_PULL_REQUEST_MIN_BRANCHES)
const createHint = computed(() => repository.repoPath === null
  ? LOCAL_PULL_REQUEST_COPY.noRepository : LOCAL_PULL_REQUEST_COPY.noBranches)

watch(() => repository.repoPath, (path) => {
  if (path !== null) void localPullRequests.load(path)
  else localPullRequests.clearRepository()
}, { immediate: true, flush: 'sync' })
useBackgroundStatusTask({
  kind: 'component-progress', active: () => providers.accountsLoading,
  subject: () => copy.restoringAccounts,
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => inbox.syncing, subject: () => PR_INBOX_COPY.syncing })

async function refreshProgramme(): Promise<void> {
  await inbox.sweep()
  await programme.initialize()
}

onMounted(() => {
  if (!providers.accountsLoaded && !providers.accountsLoading
    && !isCredentialPending(providers.accountLoadCode)
    && !providers.unavailable.some(account => 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE && account.credentialStoreReason === 'promptPending')) {
    void providers.loadAccounts()
  }
})
</script>

<template>
  <GcPageTemplate class="provider-workspace">
    <template #header><header class="pr-page-header">
      <div><h1>{{ copy.title }}</h1><p>{{ PR_INBOX_COPY.pageDescription }}</p></div>
      <div class="pr-page-actions">
        <span :title="canCreate ? undefined : createHint">
          <GcButton data-ui="pr-page.create" variant="secondary" :disabled="!canCreate" :title="canCreate ? undefined : createHint" @click="createOpen = true">{{ LOCAL_PULL_REQUEST_COPY.create }}</GcButton>
        </span>
        <GcButton data-ui="pr-page.refresh" :disabled="refreshing" @click="programmeSelected ? refreshProgramme() : inbox.sweep()">{{ PR_INBOX_COPY.refresh }}</GcButton>
      </div>
    </header></template>
    <div class="provider-content" data-ui="provider.content" style="overflow: hidden;">
      <GcProgrammeApprovalControl :repository-path="repository.repoPath" />
      <GcPullRequestInbox :programme-selected="programmeSelected" @select-programme="programmeSelected = $event" @create-local="createOpen = true">
        <template #programme><GcProgrammeView /></template>
      </GcPullRequestInbox>
    </div>
    <GcLocalPullRequests :open="createOpen" @close="createOpen = false" />
  </GcPageTemplate>
</template>

<style scoped>
.provider-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.pr-page-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); min-height: var(--gc-size-48); }
.pr-page-header h1 { font-size: calc(var(--gc-size-16) + var(--gc-ui-font-offset)); font-weight: 650; }
.pr-page-header p { color: var(--gc-tx3); font-size: var(--gc-size-12); }
.pr-page-actions { display: flex; align-items: center; gap: var(--gc-size-8); }
.provider-content { display: flex; flex-direction: column; flex: 1; gap: var(--gc-island-gap); min-height: 0; padding-top: var(--gc-island-gap); }
</style>
