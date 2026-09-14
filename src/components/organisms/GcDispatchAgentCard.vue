<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
import { SETTINGS_COPY } from '@/constants/settings'
import { RAIL_DESTINATIONS } from '@/constants/shell'

const agentsBlockedBy = RAIL_DESTINATIONS.find(destination => destination.view === 'agents')?.blockedBy ?? null
</script>

<template>
  <GcCard class="!border-dispatch-border !bg-acbg p-gc-14">
    <h2 class="flex items-center gap-gc-8 text-gc-12_5 font-semibold text-ac2">
      <GcIcon name="agents" />
      {{ DASHBOARD_COPY.dispatch }}
    </h2>
    <p class="mt-gc-6 text-gc-11_5 leading-gc-description text-tx2">{{ DASHBOARD_COPY.dispatchDescription }}</p>
    <p v-if="agentsBlockedBy !== null" aria-disabled="true" class="mt-gc-12 text-gc-11_5 leading-gc-description text-tx3">
      {{ SETTINGS_COPY.unavailableTitle }} — {{ SETTINGS_COPY.unavailableReason }} {{ agentsBlockedBy }}.
    </p>
  </GcCard>
</template>
