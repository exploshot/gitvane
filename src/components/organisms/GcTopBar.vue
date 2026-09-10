<script setup lang="ts">
import GcWindowControls from '@/components/atoms/GcWindowControls.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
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
    <GcButton class="!h-gc-36 !rounded-gc-9" :disabled="opening" @click="openRepository">
      <GcIcon name="folder" size="control" />
      {{ SHELL_COPY.open }}
    </GcButton>
    <GcRemoteConnectDialog class="!h-gc-36 !rounded-gc-9" />
    <GcButton variant="primary" disabled :title="SHELL_COPY.cloneUnavailable" class="!h-gc-36 !rounded-gc-9">
      <GcIcon name="clone" size="control" />
      {{ SHELL_COPY.clone }}
    </GcButton>
    <GcWindowControls />
  </header>
</template>
