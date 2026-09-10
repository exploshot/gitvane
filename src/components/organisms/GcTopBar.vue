<script setup lang="ts">
import GcWindowControls from '@/components/atoms/GcWindowControls.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcNavigationHistory from '@/components/molecules/GcNavigationHistory.vue'
import GcSearchField from '@/components/molecules/GcSearchField.vue'
import GcRemoteConnectDialog from '@/components/organisms/GcRemoteConnectDialog.vue'
import GcWorkspaceTabs from '@/components/organisms/GcWorkspaceTabs.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { SHELL_COPY } from '@/constants/copy'
import { TOPBAR_DRAG_REGION_CLASSES } from '@/constants/shell'

const { openRepository, opening, error } = useOpenRepository()
</script>

<template>
  <header data-tauri-drag-region class="flex h-full items-center gap-[var(--gc-shell-topbar-gap)] border-b border-bd bg-topbar px-[var(--gc-shell-topbar-padding-x)]">
    <span class="text-gc-15 font-bold">{{ SHELL_COPY.brand }}</span>
    <GcNavigationHistory />
    <GcWorkspaceTabs />
    <div data-tauri-drag-region :class="TOPBAR_DRAG_REGION_CLASSES" />
    <GcSearchField class="hidden lg:flex" />
    <span v-if="error" role="alert" class="text-gc-12 text-red">{{ error }}</span>
    <div role="group" :aria-label="SHELL_COPY.openRepositoryGroup" data-ui="repo-source.group" class="inline-flex h-gc-36 divide-x divide-bd overflow-hidden rounded-gc-9 border border-bd">
      <GcButton data-ui="repo-source.open" class="!h-full !rounded-none !border-0" :disabled="opening" @click="openRepository">
        <GcIcon name="folder" size="control" />
        {{ SHELL_COPY.open }}
      </GcButton>
      <GcMenuButton :label="SHELL_COPY.repositorySourceMenu" trigger-class="!h-full !rounded-none !border-0 px-gc-10" panel-class="min-w-gc-258">
        <GcIcon name="chevron" size="tiny" />
        <template #panel>
          <div class="flex flex-col gap-gc-2" role="none">
            <GcRemoteConnectDialog variant="ghost" role="menuitem" class="w-full !justify-start" />
            <GcButton variant="ghost" disabled :title="SHELL_COPY.cloneUnavailable" role="menuitem" data-ui="repo-source.clone" class="w-full !justify-start disabled:opacity-dimmed">
              <GcIcon name="clone" size="control" />
              {{ SHELL_COPY.clone }}
            </GcButton>
          </div>
        </template>
      </GcMenuButton>
    </div>
    <GcWindowControls />
  </header>
</template>
