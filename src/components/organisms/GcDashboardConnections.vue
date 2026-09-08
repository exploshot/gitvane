<script setup lang="ts">
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import { DASHBOARD_CONNECTIONS, WORKSPACE_COPY } from '@/constants/dashboard'
</script>

<template>
  <GcCard>
    <div class="border-b border-bd px-gc-14 py-gc-12"><GcSectionLabel :label="WORKSPACE_COPY.connections" /></div>
    <ul class="divide-y divide-bd">
      <li v-for="connection in DASHBOARD_CONNECTIONS" :key="connection.id" class="flex items-start gap-gc-10 px-gc-14 py-gc-12">
        <GcIcon :name="connection.icon" class="mt-gc-2 shrink-0 text-tx3" />
        <div class="min-w-0">
          <div class="flex flex-wrap items-center gap-x-gc-10 gap-y-gc-4">
            <h3 class="text-gc-12 font-semibold">{{ connection.title }}</h3>
            <span class="text-gc-10_5 text-tx3">{{ WORKSPACE_COPY.notAvailable }}</span>
          </div>
          <p class="mt-gc-4 text-gc-11_5 text-tx2">{{ connection.detail }}</p>
        </div>
      </li>
    </ul>
  </GcCard>
</template>
