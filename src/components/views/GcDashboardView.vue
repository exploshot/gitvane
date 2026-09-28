<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { onMounted, onUnmounted } from 'vue'

import GcAttentionQueue from '@/components/organisms/GcAttentionQueue.vue'
import GcDashboardConnections from '@/components/organisms/GcDashboardConnections.vue'
import GcRecentRepositories from '@/components/organisms/GcRecentRepositories.vue'
import GcDashboardTemplate from '@/components/templates/GcDashboardTemplate.vue'
import { useProvidersStore } from '@/stores/providers'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { WORKSPACE_COPY } from '@/constants/dashboard'

const { accounts } = storeToRefs(useProvidersStore())
const dashboard = useDashboardRepositoriesStore()

onMounted(() => dashboard.activate())
onUnmounted(() => dashboard.deactivate())
</script>

<template>
  <GcDashboardTemplate>
    <template #header>
      <h1 class="text-gc-22 font-semibold tracking-gc-heading">{{ WORKSPACE_COPY.title }}</h1>
    </template>
    <template #repositories><GcRecentRepositories /></template>
    <template #attention><GcAttentionQueue /></template>
    <template v-if="accounts.length > 0" #connections><GcDashboardConnections /></template>
  </GcDashboardTemplate>
</template>
