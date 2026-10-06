<script setup lang="ts">
import { onMounted } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcModelProviderAccount from '@/components/molecules/GcModelProviderAccount.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANES } from '@/constants/settings'
import { useModelProvidersStore } from '@/stores/modelProviders'

const providers = useModelProvidersStore()
onMounted(() => { void providers.load() })
</script>

<template>
  <p v-if="providers.loading" class="gc-settings-description" role="status">{{ copy.load }}</p>
  <p v-if="providers.error" class="gc-settings-description" role="alert">{{ providers.error }}</p>
  <GcSettingsGroup v-for="lane in MODEL_PROVIDER_LANES" :key="lane.id" :title="lane.label">
    <template v-if="providers.snapshot">
      <GcModelProviderAccount
        v-for="account in providers.snapshot.accounts.filter(entry => entry.lane === lane.id)"
        :key="account.id"
        :account="account"
      />
      <p v-if="!providers.snapshot.accounts.some(entry => entry.lane === lane.id)" class="gc-settings-row gc-settings-description">{{ copy.empty }}</p>
    </template>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.group">
    <div class="gc-settings-row">
      <button type="button" class="gc-settings-button" :disabled="providers.loading" @click="providers.load()">{{ providers.error ? copy.retry : copy.refresh }}</button>
    </div>
  </GcSettingsGroup>
</template>
