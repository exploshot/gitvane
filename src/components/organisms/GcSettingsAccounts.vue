<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcProviderIcon from '@/components/atoms/GcProviderIcon.vue'
import GcProviderConnectionForm from '@/components/organisms/GcProviderConnectionForm.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { PROVIDER_CAPABILITY_LABELS, PROVIDER_COPY as copy } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderConnectRequest } from '@/types/generated/bindings'

const providers = useProvidersStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => providers.accountsLoading,
  subject: () => copy.restoringAccounts, failure: () => providers.error })
const showConnect = ref(false)
const connectFormDismissed = ref(false)
const connectFormVisible = computed(() => showConnect.value
  || (!providers.accounts.length && !connectFormDismissed.value))

onMounted(() => { void providers.loadAccounts() })

async function connect(request: ProviderConnectRequest): Promise<void> {
  if (await providers.connect(request)) {
    showConnect.value = false
    connectFormDismissed.value = true
  }
}
function toggleConnect(): void {
  if (connectFormVisible.value) {
    showConnect.value = false
    connectFormDismissed.value = true
    void providers.cancelSignIn()
  } else {
    showConnect.value = true
  }
}
</script>

<template>
  <GcSettingsGroup :title="copy.title">
    <GcMessageRelay v-if="providers.error" :message="providers.error" />
    <template v-if="providers.unavailable.length">
      <div v-for="entry in providers.unavailable" :key="entry.connectionId" class="gc-settings-row" data-settings-accounts-unavailable>
        <div>
          <h4 class="gc-settings-label">{{ entry.connectionId }}</h4>
          <p class="gc-settings-description">{{ entry.detail }}</p>
        </div>
        <button v-if="entry.canDisconnect" type="button" class="gc-settings-button" :disabled="providers.busy" @click="providers.disconnect(entry.connectionId)">{{ copy.disconnect }}</button>
      </div>
      <div class="gc-settings-row">
        <button type="button" class="gc-settings-button" :disabled="providers.busy" @click="providers.loadAccounts()">{{ copy.retryAccounts }}</button>
      </div>
    </template>
    <div v-for="account in providers.accounts" :key="account.connectionId" class="gc-settings-row" data-settings-accounts-account>
      <div class="flex min-w-0 items-center gap-gc-10">
        <GcProviderIcon :kind="account.kind" />
        <div class="min-w-0">
          <h4 class="gc-settings-label">{{ account.login }}</h4>
          <p class="gc-settings-description">{{ copy.accountWebOrigin(account.webOrigin) }}</p>
          <template v-if="account.compatibility">
            <p class="gc-settings-description" data-settings-accounts-compatibility>{{ copy.compatibilityVerdict[account.compatibility.verdict](account.compatibility.minimumVersion) }}</p>
            <p v-if="account.compatibility.unavailableCapabilities.length" class="gc-settings-description" data-settings-accounts-unavailable-capabilities>{{ copy.unavailableCapabilities }}{{ account.compatibility.unavailableCapabilities.map(capability => PROVIDER_CAPABILITY_LABELS[capability]).join(copy.capabilitySeparator) }}</p>
          </template>
        </div>
      </div>
      <button type="button" class="gc-settings-button" :disabled="providers.busy" @click="providers.disconnect(account.connectionId)">{{ copy.disconnect }}</button>
    </div>
    <p v-if="!providers.accounts.length && !providers.accountsLoading" class="gc-settings-row gc-settings-description">{{ copy.noAccounts }}</p>
    <div class="gc-settings-row">
      <button type="button" class="gc-settings-button" data-settings-accounts-toggle @click="toggleConnect">{{ connectFormVisible ? copy.closeConnect : copy.addAccount }}</button>
    </div>
  </GcSettingsGroup>
  <GcProviderConnectionForm v-if="connectFormVisible" :busy="providers.connecting" @connect="connect" />
</template>
