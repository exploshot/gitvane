<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcBrandMark from '@/components/atoms/GcBrandMark.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import RailItem from '@/components/molecules/RailItem.vue'
import { SHELL_COPY } from '@/constants/copy'
import { RAIL_DESTINATIONS } from '@/constants/shell'
import type { ShellView } from '@/constants/shell'
import { useShellStore } from '@/stores/shell'

const shell = useShellStore()
const { activeView, repositoryOpen, pullRequestsAwaitingReview, agentsRunning } = storeToRefs(shell)

function navigate(view: ShellView): void {
  if (view === 'home' || repositoryOpen.value) shell.setActiveView(view)
}
</script>

<template>
  <nav :aria-label="SHELL_COPY.navigation" class="flex h-full flex-col items-center border-r border-bd bg-rail py-gc-10">
    <GcBrandMark class="mb-gc-16" />
    <div class="flex w-full flex-col items-center gap-gc-4">
      <RailItem
        v-for="destination in RAIL_DESTINATIONS"
        :key="destination.view"
        :icon="destination.icon"
        :label="SHELL_COPY[destination.view]"
        :active="activeView === destination.view"
        :dimmed="destination.view !== 'home' && !repositoryOpen"
        :present="destination.view === 'agents' && agentsRunning > 0"
        @select="navigate(destination.view)"
      >
        <template #badge>
          <GcCountBadge v-if="destination.view === 'pullRequests' && pullRequestsAwaitingReview > 0" :count="pullRequestsAwaitingReview" />
        </template>
      </RailItem>
    </div>
    <div class="mt-auto flex flex-col items-center gap-gc-14 pb-gc-4">
      <button type="button" disabled :title="SHELL_COPY.searchUnavailable" :aria-label="SHELL_COPY.searchUnavailable" class="text-tx3">
        <GcIcon name="search" size="utility" />
      </button>
      <button type="button" disabled :title="SHELL_COPY.settingsUnavailable" :aria-label="SHELL_COPY.settingsUnavailable" class="text-tx3">
        <GcIcon name="settings" size="utility" />
      </button>
      <GcUserAvatar :initials="SHELL_COPY.anonymousInitials" :label="SHELL_COPY.identityUnavailable" />
    </div>
  </nav>
</template>
