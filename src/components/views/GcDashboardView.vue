<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onMounted, onUnmounted, ref } from 'vue'

import GcAttentionQueue from '@/components/organisms/GcAttentionQueue.vue'
import GcDashboardConnections from '@/components/organisms/GcDashboardConnections.vue'
import GcDashboardSummary from '@/components/organisms/GcDashboardSummary.vue'
import GcRecentRepositories from '@/components/organisms/GcRecentRepositories.vue'
import GcDashboardTemplate from '@/components/templates/GcDashboardTemplate.vue'
import { useProvidersStore } from '@/stores/providers'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import type { PrInboxBucket } from '@/types/generated/bindings'

const { accounts, unavailable, accountsLoading, accountsLoaded } = storeToRefs(useProvidersStore())
const dashboard = useDashboardRepositoriesStore()
const attentionOnly = ref(false)
const bucket = ref<PrInboxBucket | null>(null)
const repositories = ref<InstanceType<typeof GcRecentRepositories> | null>(null)
const { items } = useDashboardAttention()
const attentionPaths = computed(() => [...new Set(items.value.map(item => item.repoPath))])

function showRepositories(): void {
  attentionOnly.value = false
  bucket.value = null
  repositories.value?.showAllRepositories()
}

function showAttention(): void {
  attentionOnly.value = true
  bucket.value = null
}

function showReviews(selection: PrInboxBucket): void {
  attentionOnly.value = false
  bucket.value = selection
}

onMounted(() => dashboard.activate())
onUnmounted(() => dashboard.deactivate())
</script>

<template>
  <GcDashboardTemplate>
    <template #header>
      <h1 class="text-gc-22 font-semibold tracking-gc-heading">{{ WORKSPACE_COPY.title }}</h1>
      <GcDashboardSummary :attention-only="attentionOnly" :bucket="bucket" @repositories="showRepositories" @attention="showAttention" @reviews="showReviews" />
    </template>
    <template #repositories><GcRecentRepositories ref="repositories" :attention-only="attentionOnly" :attention-paths="attentionPaths" @clear-attention-filter="attentionOnly = false" /></template>
    <template #attention><GcAttentionQueue /></template>
    <template v-if="accounts.length > 0 || unavailable.length > 0 || accountsLoading || !accountsLoaded" #connections><GcDashboardConnections v-model:bucket="bucket" /></template>
  </GcDashboardTemplate>
</template>
