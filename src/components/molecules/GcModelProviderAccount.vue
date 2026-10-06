<script setup lang="ts">
import { computed } from 'vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANE_LABELS, MODEL_PROVIDER_TIME_OPTIONS, MODEL_PROVIDER_TOOL_LABELS, MODEL_PROVIDER_TOOL_MARKS } from '@/constants/settings'
import type { ModelProviderAccount } from '@/types/generated/bindings'

const props = defineProps<{ account: ModelProviderAccount }>()
const tool = computed(() => MODEL_PROVIDER_TOOL_LABELS[props.account.tool])
const lane = computed(() => MODEL_PROVIDER_LANE_LABELS[props.account.lane])
const status = computed(() => {
  const account = props.account
  if (!account.enabled) return account.running > 0 ? copy.disabledRunning(account.running) : copy.disabled
  if (account.cooling) {
    const time = new Date(account.cooling.untilMs).toLocaleTimeString(undefined, MODEL_PROVIDER_TIME_OPTIONS)
    return account.cooling.estimated ? copy.coolingEstimated(time) : copy.cooling(time)
  }
  return account.running > 0 ? copy.running(account.running) : copy.available
})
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
    </div>
  </div>
</template>
