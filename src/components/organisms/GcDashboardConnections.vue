<script setup lang="ts">
import { computed } from 'vue'

import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import { DASHBOARD_CONNECTIONS, WORKSPACE_COPY, dashboardReviewsState } from '@/constants/dashboard'
import { useProvidersStore } from '@/stores/providers'
import { useShellStore } from '@/stores/shell'

const providers = useProvidersStore()
const shell = useShellStore()

const connections = computed(() => DASHBOARD_CONNECTIONS.map((connection) =>
  'detail' in connection
    ? { ...connection, badge: WORKSPACE_COPY.notAvailable, actionable: false }
    : { ...connection, ...dashboardReviewsState({ accounts: providers.accounts, unavailable: providers.unavailable }) },
))

function openReviews(): void {
  shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface })
}

function activate(actionable: boolean): void {
  if (actionable) openReviews()
}
</script>

<template>
  <GcCard>
    <div class="border-b border-bd px-gc-14 py-gc-12"><GcSectionLabel :label="WORKSPACE_COPY.connections" /></div>
    <ul class="divide-y divide-bd">
      <li
        v-for="connection in connections"
        :key="connection.id"
        :data-connection-id="connection.id"
        :data-connection-actionable="connection.actionable ? 'true' : 'false'"
      >
        <component
          :is="connection.actionable ? 'button' : 'div'"
          :type="connection.actionable ? 'button' : null"
          class="flex w-full items-start gap-gc-10 px-gc-14 py-gc-12 text-left"
          :class="connection.actionable ? 'cursor-pointer hover:bg-elev focus-visible:outline focus-visible:outline-ac' : ''"
          @click="activate(connection.actionable)"
        >
          <GcIcon :name="connection.icon" class="mt-gc-2 shrink-0 text-tx3" />
          <div class="min-w-0">
            <div class="flex flex-wrap items-center gap-x-gc-10 gap-y-gc-4">
              <h3 class="text-gc-12 font-semibold">{{ connection.title }}</h3>
              <span class="text-gc-10_5 text-tx3">{{ connection.badge }}</span>
            </div>
            <p class="mt-gc-4 text-gc-11_5 text-tx2">{{ connection.detail }}</p>
          </div>
        </component>
      </li>
    </ul>
  </GcCard>
</template>
