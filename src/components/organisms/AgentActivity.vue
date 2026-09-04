<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import EmptyState from '@/components/molecules/EmptyState.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
</script>

<template>
  <GcCard class="p-gc-14">
    <GcSectionLabel :label="DASHBOARD_COPY.activity" class="mb-gc-12" />
    <EmptyState icon="agents" :line="DASHBOARD_COPY.activityEmpty" />
  </GcCard>
</template>
