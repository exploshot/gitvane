<script setup lang="ts">
import { onMounted, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcPullRequestInbox from '@/components/organisms/GcPullRequestInbox.vue'
import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { PULL_REQUEST_ERROR_COPY, PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import { useToastStore } from '@/stores/toasts'

const providers = useProvidersStore()
useBackgroundStatusTask({
  kind: 'component-progress', active: () => providers.accountsLoading,
  subject: () => copy.restoringAccounts,
  failure: () => providers.error,
})
const toasts = useToastStore()

watch(() => providers.error, (error) => {
  if (error === null) return
  toasts.show({
    key: PULL_REQUEST_ERROR_TOAST_KEYS.providerAccounts,
    kind: 'error',
    message: PULL_REQUEST_ERROR_COPY.providerAccounts,
    details: providers.accountLoadDetails ?? error,
  })
  providers.error = null
  providers.accountLoadDetails = null
}, { immediate: true })

watch(() => providers.unavailable, (accounts) => {
  for (const account of accounts) {
    toasts.show({
      key: `${PULL_REQUEST_ERROR_TOAST_KEYS.providerAccountRestore}:${account.connectionId}`,
      kind: 'error',
      message: PULL_REQUEST_ERROR_COPY.providerAccountRestore,
      details: account.detail,
    })
  }
})

onMounted(() => { void providers.loadAccounts() })
</script>

<template>
  <div class="provider-workspace">
    <h1 class="page-heading">{{ copy.title }}</h1>
    <div class="provider-content" data-ui="provider.content" style="overflow: hidden;">
      <GcLocalPullRequests />
      <section v-if="providers.unavailable.length" class="provider-unavailable" role="status">
        <h2>{{ copy.unavailableAccount }}</h2>
        <div v-for="entry in providers.unavailable" :key="entry.connectionId">
          <p>{{ entry.connectionId }}: {{ copy.accountRestoreFailed }}</p>
        </div>
        <GcButton :disabled="providers.busy" @click="providers.loadAccounts()">{{ copy.retryAccounts }}</GcButton>
      </section>
      <GcCard v-if="!providers.accounts.length && !providers.accountsLoading">
        <p class="provider-intro" data-ui="provider.no-accounts">{{ copy.noAccountsSettings }}</p>
      </GcCard>
      <GcPullRequestInbox v-if="providers.accounts.length" />
    </div>
  </div>
</template>

<style scoped>
.provider-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.page-heading { position: absolute; width: var(--gc-size-1); height: var(--gc-size-1); overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
.provider-content { display: flex; flex-direction: column; flex: 1; gap: var(--gc-island-gap); min-height: 0; }
.provider-intro { padding: var(--gc-size-24); color: var(--gc-tx3); font-size: var(--gc-size-13); }
.provider-unavailable { border: var(--gc-size-1) solid var(--gc-bd); border-left: var(--gc-size-3) solid var(--gc-ac); border-radius: var(--gc-size-8); padding: var(--gc-size-12) var(--gc-size-16); font-size: var(--gc-size-13); overflow-wrap: anywhere; }
h2 { font-size: var(--gc-size-14); font-weight: 650; }
</style>
