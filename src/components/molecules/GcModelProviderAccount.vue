<script setup lang="ts">
import { computed, ref } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSettingsDisclosure from '@/components/atoms/GcSettingsDisclosure.vue'
import GcSettingsTextInput from '@/components/atoms/GcSettingsTextInput.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANE_LABELS, MODEL_PROVIDER_MIN_CONCURRENCY, MODEL_PROVIDER_TIME_OPTIONS, MODEL_PROVIDER_TOOL_LABELS, MODEL_PROVIDER_TOOL_MARKS } from '@/constants/settings'
import type { ModelProviderAccount } from '@/types/generated/bindings'

const props = defineProps<{ account: ModelProviderAccount; busy: boolean; first: boolean; last: boolean; terminalFallback?: boolean }>()
const emit = defineEmits<{
  enabled: [accountId: string, enabled: boolean]
  concurrency: [accountId: string, concurrencyCap: number]
  remove: [accountId: string]
  move: [accountId: string, direction: -1 | 1]
  signIn: [accountId: string, tool: ModelProviderAccount['tool']]
  rename: [accountId: string, label: string]
  copyCommand: [command: string]
}>()
const removing = ref(false)
const renaming = ref(false)
const editedLabel = ref(props.account.label)
const tool = computed(() => MODEL_PROVIDER_TOOL_LABELS[props.account.tool])
const lane = computed(() => MODEL_PROVIDER_LANE_LABELS[props.account.lane])
const status = computed(() => {
  const account = props.account
  if (!account.enabled) return account.running > 0 ? copy.disabledRunning(account.running) : copy.disabled
  if (account.availability === 'signedOut') return copy.signedOut
  if (account.availability === 'unreachable') return copy.unreachable
  if (account.availability === 'unavailable') return copy.accountStatusUnavailable
  if (account.cooling) {
    const time = new Date(account.cooling.untilMs).toLocaleTimeString(undefined, MODEL_PROVIDER_TIME_OPTIONS)
    return account.cooling.estimated ? copy.coolingEstimated(time) : copy.cooling(time)
  }
  if (account.running > 0) return copy.running(account.running)
  return account.availability === 'signedIn' ? copy.signedIn : copy.available
})

function setConcurrency(event: Event): void {
  if (event.target instanceof HTMLInputElement) emit('concurrency', props.account.id, Number(event.target.value))
}

function saveLabel(): void {
  const label = editedLabel.value.trim()
  if (label && label !== props.account.label) emit('rename', props.account.id, label)
  renaming.value = false
}
</script>

<template>
  <div class="gc-settings-row" data-model-provider-account>
    <div class="flex min-w-0 items-center gap-gc-10">
      <span class="gc-settings-value" aria-hidden="true">{{ MODEL_PROVIDER_TOOL_MARKS[account.tool] }}</span>
      <div class="min-w-0">
        <div v-if="renaming" class="flex gap-gc-6">
          <GcSettingsTextInput v-model="editedLabel" :label="copy.accountLabel" :disabled="busy" data-model-provider-rename-input @keyup.enter="saveLabel" />
          <GcButton :disabled="busy" data-model-provider-rename-save @click="saveLabel">{{ copy.saveLabel }}</GcButton>
        </div>
        <h4 v-else class="gc-settings-label">{{ account.label }}</h4>
        <p class="gc-settings-description">{{ copy.identity(tool, lane) }}</p>
        <p class="gc-settings-description">{{ copy.modelFamilies }} {{ account.modelFamilies.join(copy.familySeparator) }}</p>
      </div>
    </div>
    <div class="text-right">
      <span class="gc-settings-value" data-model-provider-status>{{ status }}</span>
      <p class="gc-settings-description">{{ copy.concurrency(account.concurrencyCap) }}</p>
      <GcSettingsDisclosure v-if="account.lane === 'subscription' && account.loginCommand" :label="terminalFallback ? copy.terminalFallback : copy.terminalSignIn" :open="terminalFallback">
        <code class="model-provider-login-command" data-model-provider-login-command>{{ account.loginCommand }}</code>
        <GcButton data-model-provider-copy-command @click="emit('copyCommand', account.loginCommand)">{{ copy.copyCommand }}</GcButton>
      </GcSettingsDisclosure>
    </div>
    <div class="model-provider-controls">
      <GcButton v-if="account.lane === 'subscription' && account.availability === 'signedOut'" :disabled="busy" data-model-provider-sign-in @click="emit('signIn', account.id, account.tool)">{{ copy.signIn }}</GcButton>
      <GcButton v-if="account.lane === 'subscription' && account.availability === 'unavailable'" disabled data-model-provider-unavailable>{{ copy.loginUnavailable(tool) }}</GcButton>
      <GcButton :disabled="busy" data-model-provider-rename @click="renaming = !renaming">{{ copy.rename }}</GcButton>
      <GcSettingsToggle :id="`model-provider-enabled-${account.id}`" :checked="account.enabled" :disabled="busy" :aria-label="account.enabled ? copy.disable : copy.enable" data-model-provider-enabled @change="emit('enabled', account.id, $event)" />
      <GcSettingsTextInput :model-value="String(account.concurrencyCap)" :label="copy.concurrency(account.concurrencyCap)" type="number" :min="MODEL_PROVIDER_MIN_CONCURRENCY" step="1" :disabled="busy" data-model-provider-concurrency @change="setConcurrency" />
      <GcButton :aria-label="copy.moveUp" :disabled="busy || first" data-model-provider-up @click="emit('move', account.id, -1)">↑</GcButton>
      <GcButton :aria-label="copy.moveDown" :disabled="busy || last" data-model-provider-down @click="emit('move', account.id, 1)">↓</GcButton>
      <GcButton v-if="!removing" :disabled="busy" data-model-provider-remove @click="removing = true">{{ copy.remove }}</GcButton>
    </div>
    <div v-if="removing" class="model-provider-removal">
      <p class="gc-settings-description">{{ copy.removalHelp }}</p>
      <GcButton :disabled="busy" data-model-provider-confirm-remove @click="emit('remove', account.id); removing = false">{{ copy.confirmRemove }}</GcButton>
      <GcButton :disabled="busy" @click="removing = false">{{ copy.cancelRemove }}</GcButton>
    </div>
  </div>
</template>

<style scoped>
.model-provider-controls { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: var(--gc-size-6); }
.model-provider-controls :deep(.gc-settings-input) { width: var(--gc-size-60); }
.model-provider-removal { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-8); width: 100%; }
.model-provider-login-command { overflow-wrap: anywhere; text-align: left; }
</style>
