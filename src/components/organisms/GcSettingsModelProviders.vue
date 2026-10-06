<script setup lang="ts">
import { onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcModelProviderAccount from '@/components/molecules/GcModelProviderAccount.vue'
import GcModelProviderAddForm from '@/components/molecules/GcModelProviderAddForm.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANES } from '@/constants/settings'
import { useModelProvidersStore } from '@/stores/modelProviders'
import type { AccountProfile, ModelProviderLane } from '@/types/generated/bindings'

const providers = useModelProvidersStore()
const addingLane = ref<ModelProviderLane | null>(null)
onMounted(() => { void providers.load() })

function laneAccounts(lane: ModelProviderLane) {
  return providers.snapshot?.accounts.filter(account => account.lane === lane) ?? []
}

async function add(profile: AccountProfile): Promise<void> {
  if (await providers.add(profile)) addingLane.value = null
}
</script>

<template>
  <p v-if="providers.loading" class="gc-settings-description" role="status">{{ copy.load }}</p>
  <p v-if="providers.error" class="gc-settings-description" role="alert">{{ providers.error }}</p>
  <GcSettingsGroup v-for="lane in MODEL_PROVIDER_LANES" :key="lane.id" :title="lane.label">
    <template v-if="providers.snapshot">
      <GcModelProviderAccount
        v-for="(account, index) in laneAccounts(lane.id)"
        :key="account.id"
        :account="account"
        :busy="providers.pending || providers.loading"
        :first="index === 0"
        :last="index === laneAccounts(lane.id).length - 1"
        @enabled="providers.setEnabled"
        @concurrency="providers.setConcurrency"
        @remove="providers.remove"
        @move="providers.reorder"
      />
      <p v-if="laneAccounts(lane.id).length === 0" class="gc-settings-row gc-settings-description">{{ copy.empty }}</p>
      <GcModelProviderAddForm v-if="addingLane === lane.id" :lane="lane.id" :busy="providers.pending" @add="add" />
      <div class="gc-settings-row">
        <button type="button" class="gc-settings-button" :disabled="providers.pending" :data-model-provider-add-lane="lane.id" @click="addingLane = addingLane === lane.id ? null : lane.id">{{ addingLane === lane.id ? copy.closeAdd : copy.addToLane(lane.label) }}</button>
      </div>
    </template>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.group">
    <template v-if="providers.snapshot">
      <div class="gc-settings-row"><span class="gc-settings-label">{{ copy.capacity }}</span><span class="gc-settings-value" data-model-provider-capacity>{{ providers.snapshot.availableCapacity }}</span></div>
      <div class="gc-settings-row"><span class="gc-settings-label">{{ copy.coolingCapacity }}</span><span class="gc-settings-value" data-model-provider-cooling-capacity>{{ providers.snapshot.coolingCapacity }}</span></div>
    </template>
    <div class="gc-settings-row">
      <button type="button" class="gc-settings-button" :disabled="providers.loading || providers.pending" data-model-provider-refresh @click="providers.load()">{{ providers.error ? copy.retry : copy.refresh }}</button>
    </div>
  </GcSettingsGroup>
</template>
