<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcAttentionQueue from '@/components/organisms/GcAttentionQueue.vue'
import GcDashboardConnections from '@/components/organisms/GcDashboardConnections.vue'
import GcRecentRepositories from '@/components/organisms/GcRecentRepositories.vue'
import GcDashboardTemplate from '@/components/templates/GcDashboardTemplate.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { useRepositoryStore } from '@/stores/repository'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { DASHBOARD_COPY } from '@/constants/copy'
import { UI_LOCALE } from '@/constants/locale'
import { AFTERNOON_END_HOUR, CLOCK_REFRESH_MS, DATE_FORMAT, HOUR_FORMAT, MORNING_END_HOUR } from '@/constants/shell'

const { openRepository, opening, error } = useOpenRepository()
const repository = useRepositoryStore()
const now = ref(new Date())
const dateFormatter = new Intl.DateTimeFormat(UI_LOCALE, DATE_FORMAT)
const hourFormatter = new Intl.DateTimeFormat(UI_LOCALE, HOUR_FORMAT)
const date = computed(() => dateFormatter.format(now.value))
const greeting = computed(() => {
  const hour = Number(hourFormatter.format(now.value))
  if (hour < MORNING_END_HOUR) return DASHBOARD_COPY.morning
  if (hour < AFTERNOON_END_HOUR) return DASHBOARD_COPY.afternoon
  return DASHBOARD_COPY.evening
})
let clock: ReturnType<typeof setInterval> | undefined
onMounted(() => {
  clock = setInterval(() => { now.value = new Date() }, CLOCK_REFRESH_MS)
})
onUnmounted(() => { clearInterval(clock) })
</script>

<template>
  <GcDashboardTemplate>
    <template v-if="repository.repoPath" #toolbar><span :title="repository.displayRepositoryPath ?? undefined" class="ml-auto truncate text-gc-12 text-tx2">{{ WORKSPACE_COPY.active }} · {{ repository.displayRepositoryPath }}</span></template>
    <template #header>
      <div>
        <h1 class="text-gc-22 font-bold tracking-gc-heading">{{ WORKSPACE_COPY.title }}</h1>
        <p class="mt-gc-4 text-gc-12 text-tx2">{{ greeting }} · {{ date }}</p>
      </div>
      <GcButton data-ui="dashboard.openRepository" :disabled="opening || repository.loadState === 'loading'" @click="() => openRepository()"><GcIcon name="folder" size="control" />{{ WORKSPACE_COPY.open }}</GcButton>
      <p v-if="error" role="alert" class="w-full text-gc-12 text-red">{{ error }}</p>
    </template>
    <template #repositories><GcRecentRepositories /></template>
    <template #attention><GcAttentionQueue /></template>
    <template #connections><GcDashboardConnections /></template>
  </GcDashboardTemplate>
</template>
