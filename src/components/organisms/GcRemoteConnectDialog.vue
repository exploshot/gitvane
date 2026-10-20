<script setup lang="ts">
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, nextTick, ref, useId, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcRemoteConsentModal from '@/components/organisms/GcRemoteConsentModal.vue'
import GcRemoteDirectoryPathField from '@/components/organisms/GcRemoteDirectoryPathField.vue'
import type { RemoteHostCoordinates } from '@/composables/useRemoteDirectoryBrowser'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useSshConfigHosts } from '@/composables/useSshConfigHosts'
import {
  deriveRemoteRepositoryLabel, describeSshConfigHost, REMOTE_CONNECT_COPY as copy,
  REMOTE_CONNECT_PORT, SSH_CONFIG_PORT, SSH_HOST_FILTER_MIN_COUNT,
} from '@/constants/remoteConnect'
import { REMOTE_CONSENT_COPY } from '@/constants/remoteDeploymentConsent'
import { REMOTE_SESSION_UNAVAILABLE_ERROR_CODE } from '@/constants/repositoryRefresh'
import { useRemoteCloneStore } from '@/stores/remoteClone'
import { hasFailedBundleVerification, useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useMessagesStore } from '@/stores/messages'
import { retryAlways, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import type { RemoteConnectDraft, RemoteConnectValidationField } from '@/stores/remoteConnections'
import type { SshConfigHost } from '@/types/generated/bindings'

defineOptions({ inheritAttrs: false })

withDefaults(defineProps<{ showTrigger?: boolean }>(), { showTrigger: true })
const emit = defineEmits<{ 'return-to-clone': [] }>()

type Step = 'list' | 'manual' | 'details'

const open = ref(false)
const step = ref<Step>('list')
const query = ref('')
const selectedHost = ref<SshConfigHost | null>(null)

const manualHost = ref('')
const manualUser = ref('')
const manualPort = ref<number | string>('')
const path = ref('')
const label = ref('')
const labelTouched = ref(false)
const legacyRecentPath = ref<string | null>(null)

const hostListRoot = ref<HTMLElement | null>(null)
const searchInput = ref<InstanceType<typeof GcSearchInput> | null>(null)
const manualHostInput = ref<InstanceType<typeof GcTextInput> | null>(null)
const pathField = ref<InstanceType<typeof GcRemoteDirectoryPathField> | null>(null)

const connections = useRemoteConnectionsStore()
const dashboard = useDashboardRepositoriesStore()
const backgroundTasks = useBackgroundTasksStore()
const clones = useRemoteCloneStore()
const navigation = useRepositoryNavigation()
const sshHosts = useSshConfigHosts(async () => {
  await sshHosts.load()
  if (sshHosts.state.value === 'loaded') open.value = true
})

const hostsHeadingId = `remote-connect-hosts-heading-${useId()}`
const detailsHeadingId = `remote-connect-details-heading-${useId()}`
const manualHeadingId = `remote-connect-manual-heading-${useId()}`

const filteredHosts = computed<SshConfigHost[]>(() => {
  const needle = query.value.trim().toLocaleLowerCase()
  if (needle.length === 0) return sshHosts.hosts.value
  return sshHosts.hosts.value.filter(host => host.alias.toLocaleLowerCase().includes(needle)
    || (host.hostname ?? '').toLocaleLowerCase().includes(needle))
})
const manualConnectionPort = computed(() => manualPort.value === '' ? SSH_CONFIG_PORT : Number(manualPort.value))

const draft = computed<RemoteConnectDraft>(() => {
  if (step.value === 'details' && selectedHost.value !== null) {
    return {
      host: selectedHost.value.alias,
      user: '',
      port: SSH_CONFIG_PORT,
      path: path.value,
      label: label.value,
    }
  }
  return { host: manualHost.value, user: manualUser.value, port: manualConnectionPort.value, path: path.value, label: label.value }
})

const pathFieldCoordinates = computed<RemoteHostCoordinates | null>(() => {
  if (step.value === 'details' && selectedHost.value !== null) {
    return {
      host: selectedHost.value.alias,
      user: null,
      port: SSH_CONFIG_PORT,
    }
  }
  if (step.value === 'manual') {
    return { host: manualHost.value, user: manualUser.value.length > 0 ? manualUser.value : null, port: manualConnectionPort.value }
  }
  return null
})

function invalid(field: RemoteConnectValidationField): boolean {
  return connections.validationFailure?.field === field
}

// see NGG-273: auto-fills the label from the path while untouched; typing
// re-arms once the field is cleared back to empty (a deliberate resume).
function onLabelInput(event: Event): void {
  const value = (event.target as HTMLInputElement).value.trim()
  label.value = value
  labelTouched.value = value.length > 0
}

watch(path, (newPath) => {
  if (labelTouched.value) return
  label.value = deriveRemoteRepositoryLabel(newPath)
})

function focusHostListEntry(): void {
  if (searchInput.value !== null) { searchInput.value.focus(); return }
  hostListRoot.value?.querySelector<HTMLButtonElement>('[role="option"]')?.focus()
}

// see NGG-272: options stay Tab-reachable; GcModal's trap ignores tabindex
// when finding buttons, so -1 would anchor the wrap boundary incorrectly.
function moveHostFocus(event: KeyboardEvent): void {
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
  const options = [...(hostListRoot.value?.querySelectorAll<HTMLElement>('[role="option"]') ?? [])]
  if (options.length === 0) return
  event.preventDefault()
  const current = options.findIndex(option => option === document.activeElement)
  const index = event.key === 'Home' ? 0
    : event.key === 'End' ? options.length - 1
    : current < 0 ? 0
    : Math.max(0, Math.min(options.length - 1, current + (event.key === 'ArrowDown' ? 1 : -1)))
  options[index]?.focus()
}

function resetForm(): void {
  sshHosts.reset()
  step.value = 'list'
  query.value = ''
  selectedHost.value = null
  manualHost.value = ''
  manualUser.value = ''
  manualPort.value = ''
  path.value = ''
  label.value = ''
  labelTouched.value = false
  legacyRecentPath.value = null
  dashboard.declineRemoteConsent()
}

function show(options: { legacyRecentPath?: string; label?: string } = {}): void {
  resetForm()
  legacyRecentPath.value = options.legacyRecentPath ?? null
  label.value = options.label ?? ''
  labelTouched.value = label.value.length > 0
  open.value = true
  void sshHosts.load()
}

function close(): void {
  if (connections.connecting) return
  const returningToClone = clones.consumeRemoteConnectReturn()
  open.value = false
  sshHosts.reset()
  if (returningToClone) emit('return-to-clone')
}

async function selectHost(host: SshConfigHost): Promise<void> {
  selectedHost.value = host
  step.value = 'details'
  await nextTick()
  pathField.value?.focus()
}

async function enterManual(): Promise<void> {
  selectedHost.value = null
  step.value = 'manual'
  await nextTick()
  manualHostInput.value?.focus()
}

async function backToHosts(): Promise<void> {
  selectedHost.value = null
  step.value = 'list'
  await nextTick()
  focusHostListEntry()
}

async function attemptConnect(requestedDraft: RemoteConnectDraft = draft.value,
  legacyPath: string | null = legacyRecentPath.value): Promise<void> {
  if (connections.connecting) return
  const attemptedDraft = { ...requestedDraft }
  const disconnected = legacyPath === null ? null : connections.recordFor(legacyPath)
  const recoveringEndpoint = disconnected?.health.status === 'disconnected'
    && disconnected.host === attemptedDraft.host && (disconnected.user ?? '') === attemptedDraft.user
    && disconnected.port === attemptedDraft.port && disconnected.path === attemptedDraft.path
    ? legacyPath ?? undefined : undefined
  const claim = legacyPath === null ? null : connections.claimReopenFailure(
    connections.endpointForRecent(legacyPath) ?? legacyPath, attemptedDraft)
  if (legacyPath !== null && claim === null) return
  try {
    const catalogKey = `remote-catalog:${JSON.stringify([attemptedDraft.host, attemptedDraft.user, attemptedDraft.port])}`
    const task = backgroundTasks.begin({ phase: 'running', kind: 'component-progress', repoPath: legacyPath,
      subject: copy.connecting, identityKey: legacyPath ?? JSON.stringify([attemptedDraft.host, attemptedDraft.port, attemptedDraft.path]) })
    const catalog = await connections.connect(attemptedDraft, {
      reviewApproval: code => dashboard.requestRemoteConsent(attemptedDraft, code,
        async () => {
          if (legacyPath === null) await attemptConnect(attemptedDraft, null)
          else await dashboard.openRecentRepository(legacyPath, { remoteDraft: attemptedDraft, recoveringEndpoint })
        }) })
    if (catalog === null) {
      if (legacyPath !== null) {
        const code = connections.connectFailure?.code
        const review = code === 'consentMissing' || code === 'consentArtifactUnapproved'
          ? () => dashboard.requestRemoteConsent(attemptedDraft, code,
            async () => { await dashboard.openRecentRepository(legacyPath, { remoteDraft: attemptedDraft, recoveringEndpoint }) }) : null
        dashboard.reportRemoteReopenFailure(legacyPath, claim?.message ?? connections.failureMessage ?? copy.connectFailed,
          task, attemptedDraft, review, claim?.code ?? code, recoveringEndpoint)
      }
      else backgroundTasks.fail(task, connections.failureMessage ?? copy.connectFailed, null, false,
        connections.connectFailure?.code ?? REMOTE_SESSION_UNAVAILABLE_ERROR_CODE)
      return
    }
    if (legacyPath !== null && ((claim !== null && claim.message !== null) || hasFailedBundleVerification(catalog))) {
      dashboard.reportRemoteReopenFailure(legacyPath,
        claim?.message ?? REMOTE_CONSENT_COPY.containedFailedVerification, task, attemptedDraft, null,
        claim?.code ?? undefined, recoveringEndpoint)
      return
    }
    const binding = catalog.repositories[0]
    if (binding === undefined) {
      if (legacyPath !== null) dashboard.reportRemoteReopenFailure(legacyPath, copy.catalogEmpty, task, attemptedDraft,
        null, recoveringEndpoint)
      else {
        const retry = () => attemptConnect(attemptedDraft, legacyPath)
        backgroundTasks.fail(task, copy.catalogEmpty, retryAlways(() => { void retry() }), false,
          REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, false, catalogKey)
        useMessagesStore().add({ key: catalogKey, identity: { kind: 'remote-connect', subject: catalogKey },
          failure: { kind: 'remote-connect', code: REMOTE_SESSION_UNAVAILABLE_ERROR_CODE,
            repository: attemptedDraft.path }, severity: 'error', source: copy.connectFailed, text: copy.catalogEmpty,
          action: { label: copy.retry, identity: catalogKey, run: retry } }, { toast: false })
      }
      return
    }
    const recentPath = legacyPath
    if (legacyPath === null) useMessagesStore().dismissKey(catalogKey)
    const returningToClone = clones.consumeRemoteConnectReturn()
    resetForm()
    open.value = false
    if (returningToClone && legacyPath === null) {
      backgroundTasks.settle(task)
      emit('return-to-clone')
      return
    }
    const reboundEndpoint = recentPath === null ? null
      : dashboard.rebindRemoteReopen(legacyPath ?? recentPath, binding.endpoint, recoveringEndpoint)
    try {
      const result = recentPath === null ? await navigation.openPath(binding.endpoint)
        : await dashboard.confirmRemoteReopen(binding.endpoint,
          await navigation.openPath(binding.endpoint, null, { publishFailure: false, recentPath }))
      if (recentPath !== null) {
        if ((claim !== null && claim.message !== null) || result.status === 'unavailable') {
          dashboard.restoreRemoteReopen(binding.endpoint, reboundEndpoint)
          dashboard.reportRemoteReopenFailure(recentPath,
            claim?.message ?? (result.status === 'unavailable' ? result.error?.message : null) ?? copy.connectFailed,
            task, attemptedDraft, null,
            claim?.code ?? (result.status === 'unavailable' ? result.error?.code : undefined),
            reboundEndpoint?.disconnectedEndpoint ?? recoveringEndpoint)
        } else if (result.status === 'pending') {
          dashboard.restoreRemoteReopen(binding.endpoint, reboundEndpoint)
          backgroundTasks.abandon(task)
        } else if (dashboard.upgradeRemoteRecent(recentPath, binding.endpoint) === null) {
          dashboard.restoreRemoteReopen(binding.endpoint, reboundEndpoint)
          dashboard.reportRemoteReopenFailure(recentPath, copy.connectFailed, task, attemptedDraft, null,
            undefined, reboundEndpoint?.disconnectedEndpoint ?? recoveringEndpoint)
        } else dashboard.settleRemoteReopen(recentPath, binding.endpoint, task, reboundEndpoint)
      } else backgroundTasks.settle(task)
    } catch (reason: unknown) {
      if (recentPath !== null) {
        dashboard.restoreRemoteReopen(binding.endpoint, reboundEndpoint)
        dashboard.reportRemoteReopenFailure(recentPath, errorMessage(reason, copy.connectFailed),
          task, attemptedDraft, null, claim?.code ?? ipcErrorCode(reason),
          reboundEndpoint?.disconnectedEndpoint ?? recoveringEndpoint)
      }
      else {
        backgroundTasks.fail(task, errorMessage(reason, copy.connectFailed), null, true, ipcErrorCode(reason))
        throw reason
      }
    }
  } finally {
    if (claim !== null) connections.releaseReopenFailure(claim)
  }
}

async function submit(): Promise<void> {
  await attemptConnect()
}

defineExpose({ show, close })
</script>

<template>
  <GcButton v-if="showTrigger" v-bind="$attrs" data-ui="remote-connect.trigger" :title="copy.triggerLabel" :aria-label="copy.triggerLabel" @click="show()">
    <GcIcon name="remote" size="control" />
    {{ copy.trigger }}
  </GcButton>
  <GcModal :open="open" :title="copy.dialogTitle" @close="close">
    <div class="flex w-gc-392 max-w-full min-w-0 flex-col gap-gc-16" data-ui="remote-connect.body">
      <section v-if="step === 'list'" class="flex min-w-0 flex-col gap-gc-8" :aria-labelledby="hostsHeadingId" data-ui="remote-connect.list-step">
        <GcSectionHeader :id="hostsHeadingId" variant="eyebrow" as="h3" :title="copy.hostsHeading" />

        <template v-if="sshHosts.state.value === 'loaded'">
          <GcSurface v-if="sshHosts.hosts.value.length === 0" data-ui="remote-connect.hosts-empty"><GcEmptyState icon="remote" :line="copy.hostsEmpty" /></GcSurface>
          <template v-else>
            <div v-if="sshHosts.hosts.value.length >= SSH_HOST_FILTER_MIN_COUNT" class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2">
              <span>{{ copy.hostSearchLabel }}</span>
              <GcToolbar :label="copy.hostSearchLabel" density="compact"><template #start>
              <GcSearchInput
                ref="searchInput" v-model.trim="query" data-ui="remote-connect.host-search"
                :label="copy.hostSearchLabel" :placeholder="copy.hostSearchPlaceholder"
              />
              </template></GcToolbar>
            </div>
            <div
              ref="hostListRoot" role="listbox" :aria-label="copy.hostsHeading" data-ui="remote-connect.host-list"
              class="flex max-h-gc-238 min-w-0 flex-col gap-gc-2 overflow-y-auto" @keydown="moveHostFocus"
            >
              <GcListRow :full-title="host.alias"
                v-for="host in filteredHosts" :key="host.alias" role="option"
                data-ui="remote-connect.host-option" :data-host-alias="host.alias"
                density="compact" class="rounded-gc-6"
                @click="selectHost(host)"
              >
                <template #leading><GcIcon name="remote" size="control" /></template>
                <template #title><strong class="text-gc-13">{{ host.alias }}</strong></template>
                <template #subtitle>{{ describeSshConfigHost(host) }}</template>
              </GcListRow>
            </div>
            <GcEmptyState v-if="filteredHosts.length === 0" data-ui="remote-connect.host-no-match" icon="search" :line="copy.hostsNoMatch" />
            <p class="text-gc-10_5 text-tx3">{{ copy.hostsIncludeHint }}</p>
          </template>
        </template>

        <GcButton size="textSm" variant="accent" type="button" data-ui="remote-connect.manual-entry" class="self-start" @click="enterManual">
          {{ copy.manualEntryLink }}
        </GcButton>
      </section>

      <section v-else-if="step === 'details'" class="flex min-w-0 flex-col gap-gc-12" :aria-labelledby="detailsHeadingId" data-ui="remote-connect.details-step">
        <GcSurface padding="md" class="flex items-center justify-between gap-gc-8" data-ui="remote-connect.selected-host">
          <div class="flex min-w-0 items-center gap-gc-8">
            <GcIcon name="remote" size="control" />
            <div class="flex min-w-0 flex-col">
              <strong class="truncate text-gc-13 text-tx">{{ selectedHost?.alias }}</strong>
              <small class="truncate text-gc-11 text-tx3">{{ selectedHost ? describeSshConfigHost(selectedHost) : '' }}</small>
            </div>
          </div>
          <GcButton size="textXs" variant="accent" type="button" data-ui="remote-connect.change-host" class="shrink-0" @click="backToHosts">{{ copy.changeHost }}</GcButton>
        </GcSurface>

        <GcSectionHeader :id="detailsHeadingId" variant="eyebrow" as="h3" :title="copy.repositoryDetailsHeading" />
        <form class="flex min-w-0 flex-col gap-gc-12" data-ui="remote-connect.form" @submit.prevent="submit">
          <label class="flex flex-col gap-gc-4">{{ copy.path }}
            <GcRemoteDirectoryPathField
              ref="pathField" v-model="path" :disabled="connections.connecting" :invalid="invalid('path')"
              :placeholder="copy.pathPlaceholder" data-ui="remote-connect.path"
              :coordinates="pathFieldCoordinates"
           />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.label }}
            <GcTextInput
              :value="label" type="text" required :placeholder="copy.labelPlaceholder" :disabled="connections.connecting"
              @input="onLabelInput"
              data-ui="remote-connect.label" :aria-invalid="invalid('label')"
              surface="raised" class="p-gc-6 text-tx"
            />
          </label>

          <div class="flex gap-gc-8">
            <GcButton size="sm" type="button" data-ui="remote-connect.cancel" :disabled="connections.connecting" @click="close">{{ copy.cancel }}</GcButton>
            <GcButton size="sm" variant="primary"
              type="submit" data-ui="remote-connect.submit" :disabled="connections.connecting"
            >
              {{ copy.connect }}
            </GcButton>
          </div>
        </form>
      </section>

      <section v-else class="flex min-w-0 flex-col gap-gc-12" :aria-labelledby="manualHeadingId" data-ui="remote-connect.manual-step">
        <div class="flex items-center justify-between gap-gc-8">
          <GcSectionHeader :id="manualHeadingId" variant="eyebrow" as="h3" :title="copy.manualEntryHeading" />
          <GcButton size="textXs" variant="accent" type="button" data-ui="remote-connect.back-to-hosts"  @click="backToHosts">{{ copy.backToHosts }}</GcButton>
        </div>
        <form class="flex min-w-0 flex-col gap-gc-12" data-ui="remote-connect.form" @submit.prevent="submit">
          <label class="flex flex-col gap-gc-4">{{ copy.host }}
            <GcTextInput
              ref="manualHostInput" v-model.trim="manualHost" type="text" required :placeholder="copy.hostPlaceholder" :disabled="connections.connecting"
              data-ui="remote-connect.host" :aria-invalid="invalid('host')"
              surface="raised" class="p-gc-6 text-tx"
            />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.user }}
            <GcTextInput
              v-model.trim="manualUser" type="text" :placeholder="copy.userPlaceholder" :disabled="connections.connecting"
              data-ui="remote-connect.user" :aria-invalid="invalid('user')"
              surface="raised" class="p-gc-6 text-tx"
            />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.port }}
            <GcTextInput
              v-model.number="manualPort" type="number" :min="REMOTE_CONNECT_PORT.min" :max="REMOTE_CONNECT_PORT.max" :placeholder="copy.portPlaceholder" :disabled="connections.connecting"
              data-ui="remote-connect.port" :aria-invalid="invalid('port')"
              surface="raised" class="p-gc-6 text-tx"
            />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.path }}
            <GcRemoteDirectoryPathField
              ref="pathField" v-model="path" :disabled="connections.connecting" :invalid="invalid('path')"
              :placeholder="copy.pathPlaceholder" data-ui="remote-connect.path"
              :coordinates="pathFieldCoordinates"
           />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.label }}
            <GcTextInput
              :value="label" type="text" required :placeholder="copy.labelPlaceholder" :disabled="connections.connecting"
              @input="onLabelInput"
              data-ui="remote-connect.label" :aria-invalid="invalid('label')"
              surface="raised" class="p-gc-6 text-tx"
            />
          </label>

          <div class="flex gap-gc-8">
            <GcButton size="sm" type="button" data-ui="remote-connect.cancel" :disabled="connections.connecting" @click="close">{{ copy.cancel }}</GcButton>
            <GcButton size="sm" variant="primary"
              type="submit" data-ui="remote-connect.submit" :disabled="connections.connecting"
            >
              {{ copy.connect }}
            </GcButton>
          </div>
        </form>
      </section>
    </div>
  </GcModal>
  <GcRemoteConsentModal
    :open="dashboard.remoteConsentRequest !== null" :target="dashboard.remoteConsentRequest?.target ?? null"
    :reapproval="dashboard.remoteConsentRequest?.code === 'consentArtifactUnapproved'"
    @approve="dashboard.approveRemoteConsent" @decline="dashboard.declineRemoteConsent"
 />
</template>
