<script setup lang="ts">
import GcSurface from '@/components/atoms/GcSurface.vue'
import { ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcWindowControls from '@/components/atoms/GcWindowControls.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import GcNavigationHistory from '@/components/molecules/GcNavigationHistory.vue'
import GcCloneModal from '@/components/organisms/GcCloneModal.vue'
import GcGlobalSearch from '@/components/organisms/GcGlobalSearch.vue'
import GcRemoteConnectDialog from '@/components/organisms/GcRemoteConnectDialog.vue'
import GcWorkspaceTabs from '@/components/organisms/GcWorkspaceTabs.vue'
import { useOpenRepositoryStore } from '@/stores/openRepository'
import { SHELL_COPY } from '@/constants/copy'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { TOPBAR_DRAG_REGION_CLASSES } from '@/constants/shell'
import { useShellStore, windowControlFailureKey } from '@/stores/shell'
import { useMessagesStore } from '@/stores/messages'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'

const { openRepository, opening, openResult } = useOpenRepositoryStore().createSession()
const shell = useShellStore()
const dashboard = useDashboardRepositoriesStore()
const { canGoBack, canGoForward } = storeToRefs(shell)
const openButton = ref<InstanceType<typeof GcButton> | null>(null)
const remoteConnectDialog = ref<InstanceType<typeof GcRemoteConnectDialog> | null>(null)
const cloneModal = ref<InstanceType<typeof GcCloneModal> | null>(null)

function openRemoteConnect(): void {
  openButton.value?.focus()
  remoteConnectDialog.value?.show()
}

function openClone(): void {
  openButton.value?.focus()
  cloneModal.value?.show()
}

function reopenCloneOnRemoteTab(): void {
  cloneModal.value?.reopenOnRemoteTab()
}

watch(() => shell.cloneRequestRevision, openClone)

watch(() => dashboard.remoteConnectRequest, (request) => {
  if (request !== null) remoteConnectDialog.value?.show({ legacyRecentPath: request.path, label: request.label })
})
</script>

<template>
  <header data-tauri-drag-region class="flex h-full min-w-0 items-center gap-[var(--gc-shell-topbar-gap)] bg-topbar px-[var(--gc-shell-topbar-padding-x)]">
    <GcNavigationHistory :can-go-back="canGoBack" :can-go-forward="canGoForward" @back="shell.goBack()" @forward="shell.goForward()" />
    <GcWorkspaceTabs />
    <div data-tauri-drag-region :class="TOPBAR_DRAG_REGION_CLASSES" />
    <GcGlobalSearch class="shrink-0" />
    <GcSurface role="group" :aria-label="SHELL_COPY.openRepositoryGroup" data-ui="repo-source.group" class="inline-flex h-gc-32 shrink-0 divide-x divide-bd overflow-hidden">
      <GcButton ref="openButton" data-ui="repo-source.open" :data-open-result="openResult" variant="toolbar" size="toolbar" :disabled="opening" @click="() => openRepository()">
        <GcIcon name="folder" size="control" />
        {{ SHELL_COPY.open }}
      </GcButton>
      <GcMenuButton :label="SHELL_COPY.repositorySourceMenu" trigger-class="!h-full !w-gc-30 !rounded-none !border-0 !px-0 text-tx2 hover:bg-elev2" panel-class="min-w-gc-258">
        <GcIcon name="chevron" size="tiny" />
        <template #panel>
          <GcButton unstyled
            type="button" role="menuitem" data-ui="repo-source.remote"
            :title="REMOTE_CONNECT_COPY.triggerLabel" :aria-label="REMOTE_CONNECT_COPY.triggerLabel"
            @click="openRemoteConnect"
          >
            <GcIcon name="remote" size="control" />
            {{ REMOTE_CONNECT_COPY.trigger }}
          </GcButton>
          <GcButton unstyled role="menuitem" data-ui="repo-source.clone" @click="openClone">
            <GcIcon name="clone" size="control" />
            {{ SHELL_COPY.clone }}
          </GcButton>
        </template>
      </GcMenuButton>
    </GcSurface>
    <GcRemoteConnectDialog ref="remoteConnectDialog" :show-trigger="false" @return-to-clone="reopenCloneOnRemoteTab" />
    <GcCloneModal ref="cloneModal" @connect-remote="openRemoteConnect" />
    <GcWindowControls @failure="shell.reportWindowFailure($event.operation, $event.message, $event.retry)" @success="useMessagesStore().dismissKey(windowControlFailureKey($event))" />
  </header>
</template>
