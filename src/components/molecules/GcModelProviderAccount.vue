<script setup lang="ts">
import { computed, ref } from 'vue'
import GcSettingsTextInput from '@/components/atoms/GcSettingsTextInput.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANE_LABELS, MODEL_PROVIDER_MIN_CONCURRENCY, MODEL_PROVIDER_TIME_OPTIONS, MODEL_PROVIDER_TOOL_LABELS, MODEL_PROVIDER_TOOL_MARKS } from '@/constants/settings'
import type { ModelProviderAccount } from '@/types/generated/bindings'

const props = defineProps<{ account: ModelProviderAccount; busy: boolean; first: boolean; last: boolean }>()
const emit = defineEmits<{
  enabled: [accountId: string, enabled: boolean]
  concurrency: [accountId: string, concurrencyCap: number]
  remove: [accountId: string]
  move: [accountId: string, direction: -1 | 1]
}>()
const removing = ref(false)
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
</script>

<template>
  <div class="gc-settings-row" data-model-provider-account>
    <div class="flex min-w-0 items-center gap-gc-10">
      <span class="gc-settings-value" aria-hidden="true">{{ MODEL_PROVIDER_TOOL_MARKS[account.tool] }}</span>
      <div class="min-w-0">
        <h4 class="gc-settings-label">{{ account.label }}</h4>
        <p class="gc-settings-description">{{ copy.identity(tool, lane) }}</p>
        <p class="gc-settings-description">{{ copy.modelFamilies }} {{ account.modelFamilies.join(copy.familySeparator) }}</p>
      </div>
    </div>
    <div class="text-right">
      <span class="gc-settings-value" data-model-provider-status>{{ status }}</span>
      <p class="gc-settings-description">{{ copy.concurrency(account.concurrencyCap) }}</p>
      <p v-if="(account.availability === 'signedOut' || account.availability === 'unavailable') && account.loginCommand" class="gc-settings-description model-provider-login-command" data-model-provider-login-command>{{ account.loginCommand }}</p>
    </div>
    <div class="model-provider-controls">
      <GcSettingsToggle :id="`model-provider-enabled-${account.id}`" :checked="account.enabled" :disabled="busy" :aria-label="account.enabled ? copy.disable : copy.enable" data-model-provider-enabled @change="emit('enabled', account.id, $event)" />
      <GcSettingsTextInput :model-value="String(account.concurrencyCap)" :label="copy.concurrency(account.concurrencyCap)" type="number" :min="MODEL_PROVIDER_MIN_CONCURRENCY" step="1" :disabled="busy" data-model-provider-concurrency @change="setConcurrency" />
      <button type="button" class="gc-settings-button" :aria-label="copy.moveUp" :disabled="busy || first" data-model-provider-up @click="emit('move', account.id, -1)">↑</button>
      <button type="button" class="gc-settings-button" :aria-label="copy.moveDown" :disabled="busy || last" data-model-provider-down @click="emit('move', account.id, 1)">↓</button>
      <button v-if="!removing" type="button" class="gc-settings-button" :disabled="busy" data-model-provider-remove @click="removing = true">{{ copy.remove }}</button>
    </div>
    <div v-if="removing" class="model-provider-removal">
      <p class="gc-settings-description">{{ copy.removalHelp }}</p>
      <button type="button" class="gc-settings-button" :disabled="busy" data-model-provider-confirm-remove @click="emit('remove', account.id); removing = false">{{ copy.confirmRemove }}</button>
      <button type="button" class="gc-settings-button" :disabled="busy" @click="removing = false">{{ copy.cancelRemove }}</button>
    </div>
  </div>
</template>

<style scoped>
.model-provider-controls { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: var(--gc-size-6); }
.model-provider-controls :deep(.gc-settings-input) { width: var(--gc-size-60); }
.model-provider-removal { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-8); width: 100%; }
.model-provider-login-command { overflow-wrap: anywhere; text-align: left; }
</style>
