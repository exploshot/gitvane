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
import type { ShellView } from '@/constants/shell'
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
</script>

<template>
  <nav
    :aria-label="SHELL_COPY.navigation"
    :class="topInsetClass"
    class="flex h-full flex-col items-center border-r border-bd bg-rail pb-[var(--gc-shell-rail-bottom-padding)]"
  >
    <GcBrandMark class="mb-gc-16" />
    <div class="flex w-full flex-col items-center gap-[var(--gc-shell-rail-gap)]">
      <GcRailItem
        v-for="destination in RAIL_DESTINATIONS"
        :key="destination.view"
        :icon="destination.icon"
        :label="SHELL_COPY[destination.view]"
        :active="activeView === destination.view || (activeView === 'review' && destination.view === 'pullRequests')"
        :dimmed="destination.view !== 'home' && destination.view !== 'pullRequests' && !repositoryOpen"
        @select="navigate(destination.view)"
      />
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
