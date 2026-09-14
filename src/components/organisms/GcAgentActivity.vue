<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
import { SETTINGS_COPY } from '@/constants/settings'
import { RAIL_DESTINATIONS } from '@/constants/shell'

const agentsBlockedBy = RAIL_DESTINATIONS.find(destination => destination.view === 'agents')?.blockedBy ?? null
</script>

<template>
  <GcCard class="p-gc-14">
    <GcSectionLabel :label="DASHBOARD_COPY.activity" class="mb-gc-12" />
    <GcEmptyState
      icon="agents"
      :line="DASHBOARD_COPY.activityEmpty"
      :detail="agentsBlockedBy === null ? undefined : `${SETTINGS_COPY.unavailableReason} ${agentsBlockedBy}.`"
    />
  </GcCard>
</template>
