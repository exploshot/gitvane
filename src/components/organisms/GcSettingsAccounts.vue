<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcProviderIcon from '@/components/atoms/GcProviderIcon.vue'
import GcProviderConnectionForm from '@/components/organisms/GcProviderConnectionForm.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { PROVIDER_COPY as copy } from '@/constants/providers'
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

    <template v-if="providers.unavailable.length">
      <div v-for="entry in providers.unavailable" :key="entry.connectionId" class="gc-settings-row" data-settings-accounts-unavailable>
        <div>
          <h4 class="gc-settings-label">{{ entry.connectionId }}</h4>
        </div>
        <GcButton v-if="entry.canDisconnect" type="button" class="gc-settings-button" :disabled="providers.busy" @click="providers.disconnect(entry.connectionId)">{{ copy.disconnect }}</GcButton>
      </div>
      <div class="gc-settings-row">
        <GcButton type="button" class="gc-settings-button" :disabled="providers.busy" @click="providers.loadAccounts()">{{ copy.retryAccounts }}</GcButton>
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
          </template>
        </div>
      </div>
      <GcButton type="button" class="gc-settings-button" :disabled="providers.busy" @click="providers.disconnect(account.connectionId)">{{ copy.disconnect }}</GcButton>
    </div>
    <p v-if="!providers.accounts.length && !providers.accountsLoading" class="gc-settings-row gc-settings-description">{{ copy.noAccounts }}</p>
    <div class="gc-settings-row">
      <GcButton type="button" class="gc-settings-button" data-settings-accounts-toggle @click="toggleConnect">{{ connectFormVisible ? copy.closeConnect : copy.addAccount }}</GcButton>
    </div>
  </GcSettingsGroup>
  <GcProviderConnectionForm v-if="connectFormVisible" :busy="providers.connecting" @connect="connect" />
</template>
