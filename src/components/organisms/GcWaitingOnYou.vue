<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
</script>

<template>
  <GcCard class="p-gc-6">
    <div class="flex items-center px-gc-14 pb-gc-10 pt-gc-12">
      <GcSectionLabel :label="DASHBOARD_COPY.waiting" />
      <span class="ml-auto text-gc-11 text-tx3">{{ DASHBOARD_COPY.acrossRepositories }}</span>
    </div>
    <GcEmptyState icon="pullRequests" :line="DASHBOARD_COPY.reviewEmpty" class="border-t border-bd" />
  </GcCard>
</template>
