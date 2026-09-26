<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
import { SETTINGS_COPY } from '@/constants/settings'
</script>

<template>
  <GcCard class="p-gc-14">
    <GcSectionLabel :label="DASHBOARD_COPY.activity" class="mb-gc-12" />
    <GcEmptyState
      icon="agents"
      :line="DASHBOARD_COPY.activityEmpty"
      :detail="SETTINGS_COPY.unavailableReason"
    />
  </GcCard>
</template>
