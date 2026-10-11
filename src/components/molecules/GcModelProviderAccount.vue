<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcModelProviderMark from '@/components/atoms/GcModelProviderMark.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcToggle from '@/components/atoms/GcToggle.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANE_LABELS, MODEL_PROVIDER_MIN_CONCURRENCY, MODEL_PROVIDER_TIME_OPTIONS, MODEL_PROVIDER_TOOL_LABELS } from '@/constants/settings'
import type { StatusTone } from '@/constants/shell'
import type { ModelProviderAccount } from '@/types/generated/bindings'

const props = defineProps<{ account: ModelProviderAccount; busy: boolean; first: boolean; last: boolean; signingIn: boolean; cliAvailable: boolean; terminalFallback?: boolean }>()
const emit = defineEmits<{
  enabled: [accountId: string, enabled: boolean]
  concurrency: [accountId: string, concurrencyCap: number]
  remove: [accountId: string]
  move: [accountId: string, direction: -1 | 1]
  signIn: [accountId: string, tool: ModelProviderAccount['tool']]
  rename: [accountId: string, label: string]
  copyCommand: [command: string]
}>()
const action = ref<'terminal' | 'concurrency' | 'remove' | null>(null)
const renaming = ref(false)
const editedLabel = ref(props.account.label)
const editedConcurrency = ref(String(props.account.concurrencyCap))
watch(() => props.account.label, label => { if (!renaming.value) editedLabel.value = label })
watch(() => props.account.concurrencyCap, value => { if (action.value !== 'concurrency') editedConcurrency.value = String(value) })
watch(() => props.terminalFallback, value => { if (value) action.value = 'terminal' }, { immediate: true })
const tool = computed(() => MODEL_PROVIDER_TOOL_LABELS[props.account.tool])
const lane = computed(() => MODEL_PROVIDER_LANE_LABELS[props.account.lane])
const status = computed((): { label: string; tone: StatusTone } => {
  const account = props.account
  if (props.signingIn) return { label: copy.signingInStatus, tone: 'warning' }
  if (!account.enabled) return { label: account.running > 0 ? copy.disabledRunning(account.running) : copy.disabled, tone: 'neutral' }
  if (account.availability === 'signedOut') return { label: copy.signedOut, tone: 'neutral' }
  if (account.availability === 'unavailable') return { label: account.lane === 'subscription' && !props.cliAvailable ? copy.cliMissingStatus : copy.accountStatusUnavailable, tone: 'danger' }
  if (account.availability === 'unreachable') return { label: copy.unreachable, tone: 'danger' }
  if (account.cooling) {
    const time = new Date(account.cooling.untilMs).toLocaleTimeString(undefined, MODEL_PROVIDER_TIME_OPTIONS)
    return { label: account.cooling.estimated ? copy.coolingEstimated(time) : copy.cooling(time), tone: 'warning' }
  }
  if (account.running > 0) return { label: copy.running(account.running), tone: 'warning' }
  return { label: account.availability === 'signedIn' ? copy.signedIn : copy.availableStatus, tone: 'success' }
})

function saveLabel(): void {
  const label = editedLabel.value.trim()
  if (label && label !== props.account.label) emit('rename', props.account.id, label)
  renaming.value = false
}

function cancelLabel(): void {
  editedLabel.value = props.account.label
  renaming.value = false
}

function saveConcurrency(): void {
  const value = Number(editedConcurrency.value)
  emit('concurrency', props.account.id, value)
  action.value = null
}
</script>

<template>
  <div class="model-provider-account" data-model-provider-account>
    <div class="model-provider-account-main">
      <GcModelProviderMark :tool="account.tool" />
      <div class="model-provider-account-identity">
        <div v-if="renaming" class="model-provider-rename">
          <GcTextInput variant="settings" v-model="editedLabel" :label="copy.accountLabel" :disabled="busy" data-model-provider-rename-input @keyup.enter="saveLabel" @keyup.esc="cancelLabel" />
          <GcButton size="sm" :disabled="busy" data-model-provider-rename-save @click="saveLabel">{{ copy.saveLabel }}</GcButton>
        </div>
        <div v-else class="model-provider-account-label">
          <h4 class="gc-settings-label">{{ account.label }}</h4>
          <GcIconButton :label="copy.rename" icon="pencil" :disabled="busy" data-model-provider-rename @click="renaming = true" />
        </div>
        <p class="gc-settings-description">{{ copy.accountMeta(lane, tool) }}</p>
      </div>
      <div class="model-provider-account-actions">
        <GcButton v-if="account.lane === 'subscription' && account.availability === 'signedOut' && !signingIn" size="sm" :disabled="busy" data-model-provider-sign-in @click="emit('signIn', account.id, account.tool)">{{ copy.signIn }}</GcButton>
        <GcStatusPill :tone="status.tone" :label="status.label" data-model-provider-status />
        <GcFormField class="model-provider-enabled" :label="copy.enabledLabel" inline><GcToggle :id="`model-provider-enabled-${account.id}`" :checked="account.enabled" :disabled="busy" data-model-provider-enabled @change="emit('enabled', account.id, $event)" /></GcFormField>
        <GcMenuButton :label="copy.accountActions" :disabled="busy" data-model-provider-menu>
          <GcIcon name="moreHorizontal" size="control" />
          <template #panel>
            <GcMenuItem v-if="account.lane === 'subscription'" :disabled="!cliAvailable" data-model-provider-sign-in-again @click="emit('signIn', account.id, account.tool)">{{ copy.signInAgain }}</GcMenuItem>
            <GcMenuItem v-if="account.lane === 'subscription' && account.loginCommand" data-model-provider-terminal @click="action = 'terminal'">{{ copy.terminalSignIn }}</GcMenuItem>
            <GcMenuItem data-model-provider-concurrency-action @click="action = 'concurrency'">{{ copy.maxParallelRuns }}</GcMenuItem>
            <GcMenuItem :disabled="first" data-model-provider-up @click="emit('move', account.id, -1)">{{ copy.moveUp }}</GcMenuItem>
            <GcMenuItem :disabled="last" data-model-provider-down @click="emit('move', account.id, 1)">{{ copy.moveDown }}</GcMenuItem>
            <GcMenuItem class="text-red" data-model-provider-remove @click="action = 'remove'">{{ copy.remove }}</GcMenuItem>
          </template>
        </GcMenuButton>
      </div>
    </div>
    <div v-if="action === 'terminal' && account.loginCommand" class="model-provider-account-detail" data-model-provider-terminal-detail>
      <p class="gc-settings-description">{{ copy.terminalCommandHelp }}</p>
      <code data-model-provider-login-command>{{ account.loginCommand }}</code>
      <GcButton size="sm" data-model-provider-copy-command @click="emit('copyCommand', account.loginCommand)">{{ copy.copyCommand }}</GcButton>
      <GcButton size="sm" variant="ghost" @click="action = null">{{ copy.closeDetails }}</GcButton>
    </div>
    <div v-if="action === 'concurrency'" class="model-provider-account-detail">
      <GcFormField :label="copy.maxParallelRuns"><GcTextInput variant="settings" class="model-provider-account-concurrency" v-model="editedConcurrency" :label="copy.maxParallelRuns" type="number" :min="MODEL_PROVIDER_MIN_CONCURRENCY" data-model-provider-concurrency @keyup.enter="saveConcurrency" /></GcFormField>
      <GcButton size="sm" data-model-provider-concurrency-save @click="saveConcurrency">{{ copy.saveChanges }}</GcButton>
      <GcButton size="sm" variant="ghost" @click="action = null">{{ copy.cancelSignIn }}</GcButton>
    </div>
    <div v-if="action === 'remove'" class="model-provider-account-detail">
      <p class="gc-settings-description">{{ copy.removalHelp }}</p>
      <GcButton size="sm" variant="dangerGhost" data-model-provider-confirm-remove @click="emit('remove', account.id); action = null">{{ copy.confirmRemove }}</GcButton>
      <GcButton size="sm" variant="ghost" @click="action = null">{{ copy.cancelRemove }}</GcButton>
    </div>
  </div>
</template>

<style scoped>
.model-provider-account { border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.model-provider-account:last-child { border-bottom: 0; }
.model-provider-account-main { display: flex; align-items: center; gap: var(--gc-size-16); min-height: var(--gc-size-64); padding: var(--gc-size-16); }
.model-provider-account-identity { min-width: 0; flex: 1; }
.model-provider-account-label, .model-provider-rename { display: flex; align-items: center; gap: var(--gc-size-8); }
.model-provider-account-label button { color: var(--gc-tx3); }
.model-provider-account-actions { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: var(--gc-size-8); }
.model-provider-enabled { display: inline-flex; align-items: center; gap: var(--gc-size-8); color: var(--gc-tx2); font-size: var(--gc-size-11_5); }
.model-provider-account-detail { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8) var(--gc-size-16); background: var(--gc-elev); }
.model-provider-account-detail code { width: 100%; overflow-wrap: anywhere; color: var(--gc-tx2); }
.model-provider-account-detail label { display: grid; gap: var(--gc-size-8); }
.model-provider-account-concurrency { max-width: var(--gc-size-96); }
@media (max-width: 720px) { .model-provider-account-main { flex-wrap: wrap; } .model-provider-account-actions { width: 100%; justify-content: flex-start; padding-left: var(--gc-size-48); } }
</style>
