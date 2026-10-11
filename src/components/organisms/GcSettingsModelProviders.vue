<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, ref } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcModelProviderMark from '@/components/atoms/GcModelProviderMark.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsSelect from '@/components/atoms/GcSettingsSelect.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcModelProviderAccount from '@/components/molecules/GcModelProviderAccount.vue'
import GcModelProviderAddForm from '@/components/organisms/GcModelProviderAddForm.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { AGENT_RUN_LIFECYCLE_EVENT, MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_OTHER_LANES, MODEL_PROVIDER_REFRESH_INTERVAL_MS, MODEL_PROVIDER_TILES } from '@/constants/settings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useModelProvidersStore } from '@/stores/modelProviders'
import type { AccountProfile } from '@/types/generated/bindings'

const providers = useModelProvidersStore()
const tasks = useBackgroundTasksStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => providers.loading,
  subject: () => copy.load, failure: () => providers.error })
useBackgroundStatusTask({ kind: 'component-progress', active: () => providers.pending,
  subject: () => copy.saveAccount, failure: () => providers.error })
const addOpen = ref(false)
const addingLane = ref<'apiKey' | 'local'>('apiKey')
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
  }).catch(() => { if (active) tasks.recordFailure({ kind: 'component-progress', subject: copy.load, identityKey: 'events' }, copy.eventsUnavailable, null, true) })
})

onBeforeUnmount(() => {
  active = false
  if (interval !== undefined) clearInterval(interval)
  unlisten?.()
})

async function add(profile: AccountProfile): Promise<void> {
  if (await providers.add(profile)) addOpen.value = false
}

async function copyCommand(command: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(command)
  } catch {
    tasks.recordFailure({ kind: 'component-progress', subject: copy.copyCommand, identityKey: 'clipboard' }, copy.copyFailed, null, true)
  }
}
</script>

<template>
  <GcSettingsGroup :title="copy.connectHeading">
    <div v-if="providers.snapshot" class="model-provider-tile-grid">
      <div v-for="tile in MODEL_PROVIDER_TILES" :key="tile.tool" class="model-provider-tile" :data-model-provider-tile="tile.tool">
        <div class="model-provider-tile-heading"><GcModelProviderMark :tool="tile.tool" /><div><h4>{{ tile.name }}</h4><p class="gc-settings-description">{{ tile.description }}</p></div></div>
        <div v-if="providers.snapshot[tile.tool === 'codex' ? 'codexAvailable' : 'claudeAvailable']" class="model-provider-cli-state"><GcIcon name="check" size="tiny" /><span>{{ copy.cliFound(tile.program) }}</span></div>
        <div v-else class="model-provider-cli-state model-provider-cli-missing" :data-model-provider-unavailable="tile.tool">
          <span>{{ copy.cliMissing(tile.name) }}</span>
          <p class="gc-settings-description">{{ copy.cliInstallGuidance }}</p>
          <button type="button" class="model-provider-code-chip" :aria-label="copy.copyCommand" @click="copyCommand(tile.installCommand)"><code>{{ tile.installCommand }}</code><GcIcon name="copy" size="tiny" /></button>
        </div>
        <div class="model-provider-tile-footer">
          <GcButton v-if="providers.connectingTool !== tile.tool" variant="primary" class="model-provider-connect-button" :disabled="providers.pending || providers.connectingTool !== null || !providers.snapshot[tile.tool === 'codex' ? 'codexAvailable' : 'claudeAvailable']" :data-model-provider-connect="tile.tool" @click="providers.connect(tile.tool)">{{ copy.connect }}</GcButton>
          <template v-else><GcButton variant="primary" class="model-provider-connect-button" disabled :data-model-provider-connect="tile.tool"><GcIcon name="spinner" size="status" class="animate-spin" />{{ copy.waitingForBrowser }}</GcButton><GcButton size="sm" :disabled="providers.connectingAccountId === null" data-model-provider-cancel-login @click="providers.cancelConnecting()">{{ copy.cancelSignIn }}</GcButton></template>
        </div>
      </div>
    </div>
    <div v-else class="gc-settings-row"><GcButton :disabled="providers.loading" data-model-provider-refresh @click="providers.load()">{{ providers.loading ? copy.laneLoading : copy.retry }}</GcButton></div>
  </GcSettingsGroup>

  <GcSettingsGroup :title="copy.connectedHeading">
    <template v-if="providers.snapshot">
      <GcModelProviderAccount
        v-for="(account, index) in providers.snapshot.accounts"
        :key="account.id"
        :account="account"
        :busy="providers.pending || providers.loading || providers.loginAccountIds.includes(account.id)"
        :cli-available="account.tool === 'codex' ? providers.snapshot.codexAvailable : providers.snapshot.claudeAvailable"
        :signing-in="providers.loginAccountIds.includes(account.id)"
        :terminal-fallback="providers.terminalFallbackIds.includes(account.id)"
        :first="index === 0"
        :last="index === providers.snapshot.accounts.length - 1"
        @enabled="providers.setEnabled"
        @concurrency="providers.setConcurrency"
        @remove="providers.remove"
        @move="providers.reorder"
        @sign-in="providers.signIn"
        @rename="providers.rename"
        @copy-command="copyCommand"
      />
      <GcEmptyState v-if="providers.snapshot.accounts.length === 0" icon="agents" :line="copy.noAccounts" data-model-provider-empty />
    </template>
    <p v-else class="gc-settings-row gc-settings-description">{{ providers.loading ? copy.laneLoading : copy.loadFailed }}</p>
  </GcSettingsGroup>

  <GcSettingsGroup :title="copy.otherConnections">
    <div class="gc-settings-row"><GcButton :disabled="providers.pending || providers.snapshot === null" data-model-provider-add-other @click="addOpen = true">{{ copy.addOther }}</GcButton></div>
  </GcSettingsGroup>

  <GcModal :open="addOpen" :title="copy.addOther" @close="addOpen = false">
    <div class="model-provider-add-modal">
      <label class="model-provider-add-type"><span>{{ copy.connectionType }}</span><GcSettingsSelect v-model="addingLane" :label="copy.connectionType" :options="MODEL_PROVIDER_OTHER_LANES" /></label>
      <GcModelProviderAddForm :lane="addingLane" :busy="providers.pending" @add="add" />
    </div>
  </GcModal>
</template>

<style scoped>
.model-provider-tile-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-size-16); padding: var(--gc-size-16); }
.model-provider-tile { display: flex; min-width: 0; flex-direction: column; gap: var(--gc-size-16); padding: var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); }
.model-provider-tile-heading { display: flex; align-items: flex-start; gap: var(--gc-size-8); }
.model-provider-tile-heading h4 { color: var(--gc-tx); font-size: var(--gc-size-13); font-weight: 600; }
.model-provider-tile-heading p { margin-top: var(--gc-size-8); }
.model-provider-cli-state { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); min-height: var(--gc-size-20); color: var(--gc-tx2); font-size: var(--gc-size-11_5); }
.model-provider-cli-missing { display: grid; }
.model-provider-code-chip { display: inline-flex; max-width: 100%; align-items: center; gap: var(--gc-size-8); justify-self: start; padding: var(--gc-size-8); border-radius: var(--gc-size-8); background: var(--gc-elev); color: var(--gc-tx2); }
.model-provider-code-chip code { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
.model-provider-tile-footer { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); margin-top: auto; }
.model-provider-connect-button { width: 100%; }
.model-provider-add-modal { display: grid; gap: var(--gc-size-16); width: min(100%, var(--gc-size-392)); }
.model-provider-add-type { display: grid; gap: var(--gc-size-8); }
@media (max-width: 720px) { .model-provider-tile-grid { grid-template-columns: 1fr; } }
</style>
