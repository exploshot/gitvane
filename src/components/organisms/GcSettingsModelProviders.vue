<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcModelProviderAccount from '@/components/molecules/GcModelProviderAccount.vue'
import GcModelProviderAddForm from '@/components/molecules/GcModelProviderAddForm.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { AGENT_RUN_LIFECYCLE_EVENT, MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANES, MODEL_PROVIDER_REFRESH_INTERVAL_MS } from '@/constants/settings'
import { useModelProvidersStore } from '@/stores/modelProviders'
import type { AccountProfile, ModelProviderLane } from '@/types/generated/bindings'

const providers = useModelProvidersStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => providers.loading,
  subject: () => copy.load, failure: () => providers.error })
const addingLane = ref<ModelProviderLane | null>(null)
const eventError = ref<string | null>(null)
let active = true
let interval: ReturnType<typeof setInterval> | undefined
let unlisten: (() => void) | undefined

function refresh(): void {
  if (active && !providers.loading && !providers.pending) void providers.load()
}

onMounted(() => {
  refresh()
  interval = setInterval(refresh, MODEL_PROVIDER_REFRESH_INTERVAL_MS)
  if (!isTauri()) return
  void listen<unknown>(AGENT_RUN_LIFECYCLE_EVENT, event => {
    if (typeof event.payload !== 'object' || event.payload === null) return
    const replay = (event.payload as Record<string, unknown>).replay
    if (typeof replay !== 'object' || replay === null) return
    const events = (replay as Record<string, unknown>).events
    if (Array.isArray(events) && events.length > 0) refresh()
  }).then(stop => {
    if (!active) { stop(); return }
    unlisten = stop
  }).catch(() => { if (active) eventError.value = copy.eventsUnavailable })
})

onBeforeUnmount(() => {
  active = false
  if (interval !== undefined) clearInterval(interval)
  unlisten?.()
})

function laneAccounts(lane: ModelProviderLane) {
  return providers.snapshot?.accounts.filter(account => account.lane === lane) ?? []
}

async function add(profile: AccountProfile): Promise<void> {
  if (await providers.add(profile)) addingLane.value = null
}
</script>

<template>
  <p v-if="providers.error" class="gc-settings-description" role="alert">{{ providers.error }}</p>
  <GcMessageRelay v-if="eventError" :message="eventError" />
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
      <p v-if="laneAccounts(lane.id).length === 0" class="gc-settings-row gc-settings-description" data-model-provider-lane-empty>{{ copy.emptyLane(lane.label) }}</p>
      <GcModelProviderAddForm v-if="addingLane === lane.id" :lane="lane.id" :busy="providers.pending" @add="add" />
      <div class="gc-settings-row">
        <button type="button" class="gc-settings-button" :disabled="providers.pending" :data-model-provider-add-lane="lane.id" @click="addingLane = addingLane === lane.id ? null : lane.id">{{ addingLane === lane.id ? copy.closeAdd : copy.addToLane(lane.label) }}</button>
      </div>
    </template>
    <template v-else>
      <p class="gc-settings-row gc-settings-description" data-model-provider-lane-unavailable>{{ providers.loading ? copy.laneLoading : copy.laneUnavailable }}</p>
      <div v-if="!providers.loading" class="gc-settings-row">
        <button type="button" class="gc-settings-button" :disabled="providers.pending" data-model-provider-lane-retry @click="providers.load()">{{ copy.retry }}</button>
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
