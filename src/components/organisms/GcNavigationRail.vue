<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcBrandMark from '@/components/atoms/GcBrandMark.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcRailItem from '@/components/molecules/GcRailItem.vue'
import GcFeedbackButton from '@/components/organisms/GcFeedbackButton.vue'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { SHELL_COPY } from '@/constants/copy'
import { SETTINGS_COPY, SETTINGS_ICON } from '@/constants/settings'
import {
  NAVIGATION_RAIL_BASE_TOP_INSET_CLASS,
  NAVIGATION_RAIL_TOP_INSET_CLASS,
  RAIL_DESTINATIONS,
} from '@/constants/shell'
import type { RailDestination, ShellView } from '@/constants/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useShellStore } from '@/stores/shell'

const shell = useShellStore()
const { activeView, repositoryOpen } = storeToRefs(shell)
const topInsetClass = reservesMacOsChromeInset() ? NAVIGATION_RAIL_TOP_INSET_CLASS : NAVIGATION_RAIL_BASE_TOP_INSET_CLASS

const workspace = useWorkspaceStore()
const repository = useRepositoryStore()
const navigation = useRepositoryNavigation()
function navigate(view: ShellView): void {
  if (view === 'repository' && workspace.activeTab?.kind === 'review' && repository.activeTabId !== null) {
    navigation.activateTab(repository.activeTabId)
    return
  }
  if (view === 'home' || view === 'pullRequests' || repositoryOpen.value) shell.navigate({ view, surface: shell.repositorySurface })
}
function railLabel(destination: RailDestination): string {
  return destination.blockedBy === null
    ? SHELL_COPY[destination.view]
    : `${SHELL_COPY[destination.view]} — ${SETTINGS_COPY.unavailableReason} ${destination.blockedBy}.`
}
</script>

<template>
  <nav
    :aria-label="SHELL_COPY.navigation"
    :class="topInsetClass"
    class="flex h-full flex-col items-center border-r border-bd bg-rail pb-[var(--gc-shell-rail-bottom-padding)]"
  >
    <GcBrandMark class="mb-gc-16" />
    <div class="flex w-full flex-col items-center gap-[var(--gc-shell-rail-gap)]">
      <div v-for="destination in RAIL_DESTINATIONS" :key="destination.view" class="relative">
        <GcRailItem
          :icon="destination.icon"
          :label="railLabel(destination)"
          :active="activeView === destination.view || (activeView === 'review' && destination.view === 'pullRequests')"
          :dimmed="destination.view !== 'home' && destination.view !== 'pullRequests' && !repositoryOpen"
          @select="navigate(destination.view)"
        />
        <span
          v-if="destination.blockedBy !== null"
          data-ui="rail-item.blocked-badge"
          class="pointer-events-none absolute right-gc-8 top-gc-2 rounded-gc-4 bg-elev2 px-gc-4 py-gc-1 text-gc-9 font-semibold leading-none text-tx3"
        >{{ destination.blockedBy }}</span>
      </div>
    </div>
    <div class="mt-auto flex flex-col items-center gap-[var(--gc-shell-rail-bottom-gap)] pb-gc-4">
      <GcFeedbackButton />
      <button type="button" disabled :title="SHELL_COPY.searchUnavailable" :aria-label="SHELL_COPY.searchUnavailable" class="text-tx3">
        <GcIcon name="search" size="utility" />
      </button>
      <button
        type="button"
        :title="SETTINGS_COPY.open"
        :aria-label="SETTINGS_COPY.open"
        :aria-current="activeView === 'settings'"
        class="text-tx3 hover:text-tx1 focus-visible:outline focus-visible:outline-ac"
        @click="shell.openSettings()"
      >
        <GcIcon :name="SETTINGS_ICON" size="utility" />
      </button>
      <GcUserAvatar :initials="SHELL_COPY.anonymousInitials" :label="SHELL_COPY.identityUnavailable" />
    </div>
  </nav>
</template>
