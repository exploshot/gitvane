<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'
import { storeToRefs } from 'pinia'

import GcBrandMark from '@/components/atoms/GcBrandMark.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import GcProviderIcon from '@/components/atoms/GcProviderIcon.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcRailItem from '@/components/molecules/GcRailItem.vue'
import GcFeedbackButton from '@/components/organisms/GcFeedbackButton.vue'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { SHELL_COPY } from '@/constants/copy'
import { PROVIDER_COPY } from '@/constants/providers'
import { SETTINGS_COPY, SETTINGS_ICON } from '@/constants/settings'
import {
  MIN_HIT_TARGET_CLASSES,
  NAVIGATION_RAIL_BASE_TOP_INSET_CLASS,
  NAVIGATION_RAIL_TOP_INSET_CLASS,
  RAIL_DESTINATIONS,
} from '@/constants/shell'
import type { ShellView } from '@/constants/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useShellStore } from '@/stores/shell'
import { useProvidersStore } from '@/stores/providers'

const shell = useShellStore()
const { activeView, repositoryOpen } = storeToRefs(shell)
const topInsetClass = reservesMacOsChromeInset() ? NAVIGATION_RAIL_TOP_INSET_CLASS : NAVIGATION_RAIL_BASE_TOP_INSET_CLASS

const workspace = useWorkspaceStore()
const repository = useRepositoryStore()
const providers = useProvidersStore()
const { accounts } = storeToRefs(providers)
const navigation = useRepositoryNavigation()
const connectedAccount = computed(() => accounts.value[0] ?? null)
const accountMenuLabel = computed(() => connectedAccount.value
  ? PROVIDER_COPY.accountMenuFor(connectedAccount.value.login)
  : PROVIDER_COPY.accountMenu)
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
      <div v-for="destination in RAIL_DESTINATIONS" :key="destination.view">
        <GcRailItem
          :icon="destination.icon"
          :label="SHELL_COPY[destination.view]"
          :active="activeView === destination.view || (activeView === 'review' && destination.view === 'pullRequests')"
          :dimmed="destination.view !== 'home' && destination.view !== 'pullRequests' && !repositoryOpen"
          @select="navigate(destination.view)"
       />
      </div>
    </div>
    <div class="mt-auto flex flex-col items-center gap-[var(--gc-shell-rail-bottom-gap)] pb-gc-4">
      <GcFeedbackButton />
      <GcButton unstyled
        type="button"
        :title="SETTINGS_COPY.open"
        :aria-label="SETTINGS_COPY.open"
        :aria-current="activeView === 'settings'"
        :class="[MIN_HIT_TARGET_CLASSES, 'text-tx3 hover:text-tx1 focus-visible:outline focus-visible:outline-ac']"
        @click="shell.openSettings()"
      >
        <GcIcon :name="SETTINGS_ICON" size="utility" />
      </GcButton>
      <GcMenuButton :label="accountMenuLabel" trigger-class="rounded-full focus-visible:outline focus-visible:outline-ac" panel-class="min-w-gc-210">
        <GcUserAvatar
          :initials="connectedAccount ? PROVIDER_COPY.accountInitials(connectedAccount.login) : SHELL_COPY.anonymousInitials"
          :label="connectedAccount?.login ?? PROVIDER_COPY.accountMenu"
       />
        <template #panel>
          <div class="flex flex-col gap-gc-2" role="none">
            <div v-for="account in accounts" :key="account.connectionId" class="flex items-center gap-gc-8 px-gc-8 py-gc-6 text-gc-12 text-tx2" role="presentation">
              <GcProviderIcon :kind="account.kind" />
              <span class="min-w-0 truncate">{{ account.login }}</span>
            </div>
            <GcButton unstyled type="button" role="menuitem" class="rounded-gc-6 px-gc-8 py-gc-7 text-left text-gc-12 text-tx hover:bg-elev" @click="shell.openSettings('accounts')">
              {{ PROVIDER_COPY.manageAccounts }}
            </GcButton>
          </div>
        </template>
      </GcMenuButton>
    </div>
  </nav>
</template>
