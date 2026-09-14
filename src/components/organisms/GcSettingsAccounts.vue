<script setup lang="ts">
import { onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcProviderConnectionForm from '@/components/organisms/GcProviderConnectionForm.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderConnectRequest } from '@/types/generated/bindings'

const providers = useProvidersStore()
const showConnect = ref(false)

onMounted(() => { void providers.loadAccounts() })

async function connect(request: ProviderConnectRequest): Promise<void> {
  if (await providers.connect(request)) showConnect.value = false
}
function toggleConnect(): void {
  showConnect.value = !showConnect.value
  if (!showConnect.value) void providers.cancelSignIn()
}
</script>

<template>
  <GcSettingsGroup :title="copy.title">
    <p v-if="providers.error" class="gc-settings-row gc-settings-description" role="alert">{{ providers.error }}</p>
    <p v-if="providers.accountsLoading" class="gc-settings-row gc-settings-description" role="status" data-settings-accounts-loading>{{ copy.restoringAccounts }}</p>
    <template v-if="providers.unavailable.length">
      <div v-for="entry in providers.unavailable" :key="entry.connectionId" class="gc-settings-row" data-settings-accounts-unavailable>
        <div>
          <h4 class="gc-settings-label">{{ entry.connectionId }}</h4>
          <p class="gc-settings-description">{{ entry.detail }}</p>
        </div>
        <button v-if="entry.canDisconnect" type="button" class="gc-settings-button" :disabled="providers.busy || providers.submitting" @click="providers.disconnect(entry.connectionId)">{{ copy.disconnect }}</button>
      </div>
      <div class="gc-settings-row">
        <button type="button" class="gc-settings-button" :disabled="providers.busy || providers.submitting" @click="providers.loadAccounts()">{{ copy.retryAccounts }}</button>
      </div>
    </template>
    <div v-for="account in providers.accounts" :key="account.connectionId" class="gc-settings-row" data-settings-accounts-account>
      <div>
        <h4 class="gc-settings-label">{{ account.login }}</h4>
        <p class="gc-settings-description">{{ account.webOrigin }}</p>
      </div>
      <button type="button" class="gc-settings-button" :disabled="providers.busy || providers.submitting" @click="providers.disconnect(account.connectionId)">{{ copy.disconnect }}</button>
    </div>
    <p v-if="!providers.accounts.length && !providers.accountsLoading" class="gc-settings-row gc-settings-description">{{ copy.noAccounts }}</p>
    <div class="gc-settings-row">
      <button type="button" class="gc-settings-button" data-settings-accounts-toggle :disabled="providers.submitting" @click="toggleConnect">{{ showConnect ? copy.closeConnect : copy.addAccount }}</button>
    </div>
  </GcSettingsGroup>
  <GcProviderConnectionForm v-if="!providers.accounts.length || showConnect" :busy="providers.connecting" @connect="connect" />
</template>
