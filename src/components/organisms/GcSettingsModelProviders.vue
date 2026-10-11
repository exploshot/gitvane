<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSettingsDisclosure from '@/components/atoms/GcSettingsDisclosure.vue'
import GcModelProviderAccount from '@/components/molecules/GcModelProviderAccount.vue'
import GcModelProviderAddForm from '@/components/organisms/GcModelProviderAddForm.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { AGENT_RUN_LIFECYCLE_EVENT, MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANES, MODEL_PROVIDER_OTHER_LANES, MODEL_PROVIDER_REFRESH_INTERVAL_MS } from '@/constants/settings'
import { useModelProvidersStore } from '@/stores/modelProviders'
import type { AccountProfile, ModelProviderLane } from '@/types/generated/bindings'

const providers = useModelProvidersStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => providers.loading,
  subject: () => copy.load, failure: () => providers.error })
const addingLane = ref<'apiKey' | 'local' | null>(null)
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

function copyCommand(command: string): void {
  void navigator.clipboard.writeText(command)
}
</script>

<template>

  <GcSettingsGroup :title="copy.connections">
    <div v-if="providers.snapshot" class="gc-settings-row flex gap-gc-8">
      <div>
        <GcButton variant="primary" :disabled="providers.pending || providers.snapshot.claudeAvailable === false" data-model-provider-connect-claude @click="providers.connect('claude_code')">{{ copy.connectClaude }}</GcButton>
        <p v-if="providers.snapshot.claudeAvailable === false" class="gc-settings-description" data-model-provider-claude-unavailable>{{ copy.loginUnavailable(copy.toolClaude) }}</p>
      </div>
      <div>
        <GcButton variant="primary" :disabled="providers.pending || providers.snapshot.codexAvailable === false" data-model-provider-connect-codex @click="providers.connect('codex')">{{ copy.connectCodex }}</GcButton>
        <p v-if="providers.snapshot.codexAvailable === false" class="gc-settings-description" data-model-provider-codex-unavailable>{{ copy.loginUnavailable(copy.toolCodex) }}</p>
      </div>
    </div>
    <GcSettingsDisclosure :label="copy.otherConnections" data-model-provider-other-connections>
      <div v-for="lane in MODEL_PROVIDER_OTHER_LANES" :key="lane.id" class="gc-settings-row">
        <GcButton :disabled="providers.pending" :data-model-provider-add-lane="lane.id" @click="addingLane = addingLane === lane.id ? null : lane.id">{{ addingLane === lane.id ? copy.closeAdd : copy.addToLane(lane.label) }}</GcButton>
        <GcModelProviderAddForm v-if="addingLane === lane.id" :lane="lane.id" :busy="providers.pending" @add="add" />
      </div>
    </GcSettingsDisclosure>
  </GcSettingsGroup>
  <GcSettingsGroup v-for="lane in MODEL_PROVIDER_LANES" :key="lane.id" :title="lane.label">
    <template v-if="providers.snapshot">
      <GcModelProviderAccount
        v-for="(account, index) in laneAccounts(lane.id)"
        :key="account.id"
        :account="account"
        :busy="providers.pending || providers.loading || providers.loginAccountIds.includes(account.id)"
        :terminal-fallback="providers.terminalFallbackIds.includes(account.id)"
        :first="index === 0"
        :last="index === laneAccounts(lane.id).length - 1"
        @enabled="providers.setEnabled"
        @concurrency="providers.setConcurrency"
        @remove="providers.remove"
        @move="providers.reorder"
        @sign-in="providers.signIn"
        @rename="providers.rename"
        @copy-command="copyCommand"
      />
      <p v-if="laneAccounts(lane.id).length === 0" class="gc-settings-row gc-settings-description" data-model-provider-lane-empty>{{ lane.id === 'subscription' ? copy.emptySubscription : copy.emptyLane(lane.label) }}</p>
    </template>
    <template v-else>
      <p v-if="providers.loading" class="gc-settings-row gc-settings-description" data-model-provider-lane-unavailable>{{ copy.laneLoading }}</p>
      <div v-if="!providers.loading" class="gc-settings-row">
        <GcButton :disabled="providers.pending" data-model-provider-lane-retry @click="providers.load()">{{ copy.retry }}</GcButton>
      </div>
    </template>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.group">
    <template v-if="providers.snapshot">
      <div class="gc-settings-row"><span class="gc-settings-label">{{ copy.capacity }}</span><span class="gc-settings-value" data-model-provider-capacity>{{ providers.snapshot.availableCapacity }}</span></div>
      <div class="gc-settings-row"><span class="gc-settings-label">{{ copy.coolingCapacity }}</span><span class="gc-settings-value" data-model-provider-cooling-capacity>{{ providers.snapshot.coolingCapacity }}</span></div>
    </template>
    <div class="gc-settings-row">
      <GcButton :disabled="providers.loading || providers.pending" data-model-provider-refresh @click="providers.load()">{{ providers.error ? copy.retry : copy.refresh }}</GcButton>
    </div>
  </GcSettingsGroup>
</template>
