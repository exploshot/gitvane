<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onMounted, onUnmounted, ref } from 'vue'

import AgentActivity from '@/components/organisms/AgentActivity.vue'
import DispatchAgentCard from '@/components/organisms/DispatchAgentCard.vue'
import RecentRepositories from '@/components/organisms/RecentRepositories.vue'
import WaitingOnYou from '@/components/organisms/WaitingOnYou.vue'
import { DASHBOARD_COPY, SHELL_COPY } from '@/constants/copy'
import { AFTERNOON_END_HOUR, CLOCK_REFRESH_MS, DATE_FORMAT, HOUR_FORMAT, HOUR_LOCALE, MORNING_END_HOUR } from '@/constants/shell'
import { useShellStore } from '@/stores/shell'

const { agentsRunning, pullRequestsAwaitingReview } = storeToRefs(useShellStore())
const now = ref(new Date())
const dateFormatter = new Intl.DateTimeFormat(undefined, DATE_FORMAT)
const hourFormatter = new Intl.DateTimeFormat(HOUR_LOCALE, HOUR_FORMAT)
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
  <div>
    <h1 class="text-gc-22 font-bold tracking-gc-heading">{{ greeting }}</h1>
    <p class="mt-gc-4 text-gc-13 text-tx2">
      {{ date }}{{ SHELL_COPY.separator }}<span class="text-green">{{ SHELL_COPY.agentsActive(agentsRunning) }}</span>{{ SHELL_COPY.separator }}{{ DASHBOARD_COPY.reviewsNeeded(pullRequestsAwaitingReview) }}
    </p>
    <RecentRepositories />
    <div class="mt-gc-26 grid grid-cols-1 gap-gc-16 lg:grid-cols-[var(--gc-dashboard-columns)]">
      <WaitingOnYou />
      <div class="flex flex-col gap-gc-16">
        <AgentActivity />
        <DispatchAgentCard />
      </div>
    </div>
  </div>
</template>
