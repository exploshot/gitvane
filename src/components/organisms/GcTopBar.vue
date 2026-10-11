<script setup lang="ts">
import { ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcWindowControls from '@/components/atoms/GcWindowControls.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcNavigationHistory from '@/components/molecules/GcNavigationHistory.vue'
import GcCloneModal from '@/components/organisms/GcCloneModal.vue'
import GcGlobalSearch from '@/components/organisms/GcGlobalSearch.vue'
import GcRemoteConnectDialog from '@/components/organisms/GcRemoteConnectDialog.vue'
import GcWorkspaceTabs from '@/components/organisms/GcWorkspaceTabs.vue'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { SHELL_COPY } from '@/constants/copy'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { TOPBAR_DRAG_REGION_CLASSES } from '@/constants/shell'
import { WINDOW_CHROME_COPY } from '@/constants/windowChrome'
import { useMessagesStore } from '@/stores/messages'
import { useShellStore } from '@/stores/shell'

const { openRepository, opening, error, openResult } = useOpenRepository()
const messages = useMessagesStore()
const shell = useShellStore()
const { canGoBack, canGoForward } = storeToRefs(shell)
function reportWindowFailure(failure: string): void {
  messages.add({ key: `window:${failure}`, severity: 'error', source: WINDOW_CHROME_COPY.controls, text: failure })
}
watch(error, failure => {
  if (failure) messages.add({ key: `open-repository:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure })
})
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
</script>

<template>
  <header data-tauri-drag-region class="flex h-full min-w-0 items-center gap-[var(--gc-shell-topbar-gap)] bg-topbar px-[var(--gc-shell-topbar-padding-x)]">
    <GcNavigationHistory :can-go-back="canGoBack" :can-go-forward="canGoForward" @back="shell.goBack()" @forward="shell.goForward()" />
    <GcWorkspaceTabs />
    <div data-tauri-drag-region :class="TOPBAR_DRAG_REGION_CLASSES" />
    <GcGlobalSearch class="shrink-0" />
    <div role="group" :aria-label="SHELL_COPY.openRepositoryGroup" data-ui="repo-source.group" class="inline-flex h-gc-32 shrink-0 divide-x divide-bd overflow-hidden rounded-gc-7 border border-bd bg-elev">
      <GcButton ref="openButton" data-ui="repo-source.open" :data-open-result="openResult" class="!h-full !rounded-none !border-0 !px-gc-12 !font-medium !text-tx hover:bg-elev2" :disabled="opening" @click="() => openRepository()">
        <GcIcon name="folder" size="control" />
        {{ SHELL_COPY.open }}
      </GcButton>
      <GcMenuButton :label="SHELL_COPY.repositorySourceMenu" trigger-class="!h-full !w-gc-30 !rounded-none !border-0 !px-0 text-tx2 hover:bg-elev2" panel-class="min-w-gc-258">
        <GcIcon name="chevron" size="tiny" />
        <template #panel>
          <div class="flex flex-col gap-gc-2" role="none">
            <GcButton unstyled
              type="button" role="menuitem" data-ui="repo-source.remote"
              :title="REMOTE_CONNECT_COPY.triggerLabel" :aria-label="REMOTE_CONNECT_COPY.triggerLabel"
              class="flex h-gc-34 w-full items-center gap-gc-9 rounded-gc-8 px-gc-15 text-left text-gc-13 font-semibold text-tx2 hover:bg-elev"
              @click="openRemoteConnect"
            >
              <GcIcon name="remote" size="control" />
              {{ REMOTE_CONNECT_COPY.trigger }}
            </GcButton>
            <GcButton variant="ghost" role="menuitem" data-ui="repo-source.clone" class="w-full !justify-start" @click="openClone">
              <GcIcon name="clone" size="control" />
              {{ SHELL_COPY.clone }}
            </GcButton>
          </div>
        </template>
      </GcMenuButton>
    </div>
    <GcRemoteConnectDialog ref="remoteConnectDialog" :show-trigger="false" @return-to-clone="reopenCloneOnRemoteTab" />
    <GcCloneModal ref="cloneModal" @connect-remote="openRemoteConnect" />
    <GcWindowControls @failure="reportWindowFailure" />
  </header>
</template>
