<script setup lang="ts">
import { onMounted } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcPullRequestInbox from '@/components/organisms/GcPullRequestInbox.vue'
import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'

const providers = useProvidersStore()

onMounted(() => { void providers.loadAccounts() })
</script>

<template>
  <div class="provider-workspace">
    <h1 class="page-heading">{{ copy.title }}</h1>
    <div class="provider-content" data-ui="provider.content" style="overflow: hidden;">
      <GcLocalPullRequests />
      <div v-if="providers.error" class="provider-error" role="alert">{{ providers.error }}</div>
      <p v-if="providers.accountsLoading" class="provider-loading" role="status" data-ui="provider.accounts-loading">{{ copy.restoringAccounts }}</p>
      <section v-if="providers.unavailable.length" class="provider-error" role="alert">
        <h2>{{ copy.unavailableAccount }}</h2>
        <div v-for="entry in providers.unavailable" :key="entry.connectionId">
          <p>{{ entry.connectionId }}: {{ entry.detail }}</p>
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
.provider-error { border: var(--gc-size-1) solid var(--gc-bd); border-left: var(--gc-size-3) solid var(--gc-ac); border-radius: var(--gc-size-8); padding: var(--gc-size-12) var(--gc-size-16); font-size: var(--gc-size-13); overflow-wrap: anywhere; }
.provider-loading { padding: var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-13); }
h2 { font-size: var(--gc-size-14); font-weight: 650; }
</style>
