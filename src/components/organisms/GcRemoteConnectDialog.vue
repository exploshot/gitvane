<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, nextTick, ref, useId, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcRemoteConsentModal from '@/components/organisms/GcRemoteConsentModal.vue'
import GcRemoteDirectoryPathField from '@/components/molecules/GcRemoteDirectoryPathField.vue'
import type { RemoteHostCoordinates } from '@/composables/useRemoteDirectoryBrowser'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useSshConfigHosts } from '@/composables/useSshConfigHosts'
import {
  deriveRemoteRepositoryLabel, describeSshConfigHost, REMOTE_CONNECT_COPY as copy,
  REMOTE_CONNECT_PORT, remoteConnectFailureDetails, SSH_CONFIG_PORT, SSH_HOST_FILTER_MIN_COUNT,
} from '@/constants/remoteConnect'
import { buildRemoteDeploymentTarget } from '@/constants/remoteDeploymentConsent'
import { useRemoteCloneStore } from '@/stores/remoteClone'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectDraft, RemoteConnectValidationField } from '@/stores/remoteConnections'
import type { RemoteDeploymentTarget, SshConfigHost } from '@/types/generated/bindings'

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
const emptyCatalog = ref(false)

const hostListRoot = ref<HTMLElement | null>(null)
const searchInput = ref<HTMLInputElement | null>(null)
const manualHostInput = ref<HTMLInputElement | null>(null)
const pathField = ref<InstanceType<typeof GcRemoteDirectoryPathField> | null>(null)

const connections = useRemoteConnectionsStore()
const clones = useRemoteCloneStore()
const navigation = useRepositoryNavigation()
const sshHosts = useSshConfigHosts()

const errorId = `remote-connect-error-${useId()}`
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

const errorMessage = computed(() => {
  if (connections.validationFailure !== null) return connections.validationFailure.message
  if (connections.connectFailure !== null) return remoteConnectFailureDetails(connections.connectFailure)
  return connections.connectError
})

// see NGG-277: these are the only two failures a consent modal can resolve -
// every other RemoteConnectFailureCode dead-ends here same as before.
const consentFailureCode = computed<'consentMissing' | 'consentArtifactUnapproved' | null>(() => {
  const code = connections.connectFailure?.code
  return code === 'consentMissing' || code === 'consentArtifactUnapproved' ? code : null
})
const showConsentModal = ref(false)
const consentTarget = ref<RemoteDeploymentTarget | null>(null)
const consentReapproval = computed(() => consentFailureCode.value === 'consentArtifactUnapproved')

function openConsent(): void {
  consentTarget.value = buildRemoteDeploymentTarget(draft.value)
  showConsentModal.value = true
}

function declineConsent(): void {
  showConsentModal.value = false
  consentTarget.value = null
}

async function approveConsent(): Promise<void> {
  showConsentModal.value = false
  consentTarget.value = null
  await attemptConnect()
}

function describedBy(field: RemoteConnectValidationField): string | undefined {
  return connections.validationFailure?.field === field ? errorId : undefined
}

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
  step.value = 'list'
  query.value = ''
  selectedHost.value = null
  manualHost.value = ''
  manualUser.value = ''
  manualPort.value = ''
  path.value = ''
  label.value = ''
  labelTouched.value = false
  emptyCatalog.value = false
  showConsentModal.value = false
  consentTarget.value = null
}

function show(): void {
  resetForm()
  open.value = true
  void sshHosts.load()
}

function close(): void {
  if (connections.connecting) return
  const returningToClone = clones.consumeRemoteConnectReturn()
  open.value = false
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

async function attemptConnect(): Promise<void> {
  emptyCatalog.value = false
  const catalog = await connections.connect(draft.value)
  if (catalog === null) return
  const binding = catalog.repositories[0]
  if (binding === undefined) {
    emptyCatalog.value = true
    return
  }
  const returningToClone = clones.consumeRemoteConnectReturn()
  resetForm()
  open.value = false
  if (returningToClone) { emit('return-to-clone'); return }
  await navigation.openPath(binding.endpoint)
}

async function submit(): Promise<void> {
  await attemptConnect()
}

defineExpose({ show, close })
</script>

<template>
  <GcButton v-if="showTrigger" v-bind="$attrs" data-ui="remote-connect.trigger" :title="copy.triggerLabel" :aria-label="copy.triggerLabel" @click="show">
    <GcIcon name="remote" size="control" />
    {{ copy.trigger }}
  </GcButton>
  <GcModal :open="open" :title="copy.dialogTitle" @close="close">
    <div class="flex w-gc-392 max-w-full min-w-0 flex-col gap-gc-16" data-ui="remote-connect.body">
      <section v-if="step === 'list'" class="flex min-w-0 flex-col gap-gc-8" :aria-labelledby="hostsHeadingId" data-ui="remote-connect.list-step">
        <h3 :id="hostsHeadingId" class="text-gc-11 font-semibold uppercase tracking-gc-section text-tx3">{{ copy.hostsHeading }}</h3>

        <p v-if="sshHosts.state.value === 'loading'" role="status" data-ui="remote-connect.hosts-loading" class="rounded-gc-6 border border-bd bg-elev p-gc-10 text-gc-12 text-tx2">
          {{ copy.hostsLoading }}
        </p>

        <div v-else-if="sshHosts.state.value === 'error'" role="alert" data-ui="remote-connect.hosts-error" class="flex flex-col gap-gc-6 rounded-gc-6 border border-bd bg-elev p-gc-10 text-gc-12">
          <div class="flex items-center gap-gc-6 text-tx"><GcIcon name="warning" size="control" />{{ copy.hostsReadFailed }}</div>
          <p class="text-tx2">{{ sshHosts.error.value }}</p>
          <button type="button" data-ui="remote-connect.hosts-retry" class="self-start text-ac" @click="sshHosts.load">{{ copy.retry }}</button>
        </div>

        <template v-else>
          <p v-if="sshHosts.hosts.value.length === 0" data-ui="remote-connect.hosts-empty" class="rounded-gc-6 border border-bd bg-elev p-gc-10 text-gc-12 text-tx2">
            {{ copy.hostsEmpty }}
          </p>
          <template v-else>
            <label v-if="sshHosts.hosts.value.length >= SSH_HOST_FILTER_MIN_COUNT" class="flex flex-col gap-gc-4 text-gc-11_5 text-tx2">
              {{ copy.hostSearchLabel }}
              <input
                ref="searchInput" v-model.trim="query" type="search" data-ui="remote-connect.host-search"
                :placeholder="copy.hostSearchPlaceholder" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
              >
            </label>
            <div
              ref="hostListRoot" role="listbox" :aria-label="copy.hostsHeading" data-ui="remote-connect.host-list"
              class="flex max-h-gc-238 min-w-0 flex-col gap-gc-2 overflow-y-auto" @keydown="moveHostFocus"
            >
              <button
                v-for="host in filteredHosts" :key="host.alias" type="button" role="option"
                data-ui="remote-connect.host-option" :data-host-alias="host.alias"
                class="flex min-w-0 items-center gap-gc-8 rounded-gc-6 p-gc-8 text-left hover:bg-elev focus-visible:outline focus-visible:outline-ac"
                @click="selectHost(host)"
              >
                <GcIcon name="remote" size="control" />
                <span class="flex min-w-0 flex-col">
                  <strong class="truncate text-gc-13 text-tx">{{ host.alias }}</strong>
                  <small class="truncate text-gc-11 text-tx3">{{ describeSshConfigHost(host) }}</small>
                </span>
              </button>
            </div>
            <p v-if="filteredHosts.length === 0" data-ui="remote-connect.host-no-match" class="text-gc-12 text-tx2">{{ copy.hostsNoMatch }}</p>
            <p class="text-gc-10_5 text-tx3">{{ copy.hostsIncludeHint }}</p>
          </template>
        </template>

        <button type="button" data-ui="remote-connect.manual-entry" class="self-start text-gc-12 text-ac" @click="enterManual">
          {{ copy.manualEntryLink }}
        </button>
      </section>

      <section v-else-if="step === 'details'" class="flex min-w-0 flex-col gap-gc-12" :aria-labelledby="detailsHeadingId" data-ui="remote-connect.details-step">
        <div class="flex min-w-0 items-center justify-between gap-gc-8 rounded-gc-6 border border-bd bg-elev p-gc-10" data-ui="remote-connect.selected-host">
          <div class="flex min-w-0 items-center gap-gc-8">
            <GcIcon name="remote" size="control" />
            <div class="flex min-w-0 flex-col">
              <strong class="truncate text-gc-13 text-tx">{{ selectedHost?.alias }}</strong>
              <small class="truncate text-gc-11 text-tx3">{{ selectedHost ? describeSshConfigHost(selectedHost) : '' }}</small>
            </div>
          </div>
          <button type="button" data-ui="remote-connect.change-host" class="shrink-0 text-gc-11_5 text-ac" @click="backToHosts">{{ copy.changeHost }}</button>
        </div>

        <h3 :id="detailsHeadingId" class="text-gc-11 font-semibold uppercase tracking-gc-section text-tx3">{{ copy.repositoryDetailsHeading }}</h3>
        <form class="flex min-w-0 flex-col gap-gc-12" data-ui="remote-connect.form" @submit.prevent="submit">
          <p v-if="emptyCatalog" role="status" data-ui="remote-connect.catalog-empty" class="rounded-gc-6 border border-bd bg-elev p-gc-10 text-gc-12 text-tx2">
            {{ copy.catalogEmpty }}
          </p>
          <label class="flex flex-col gap-gc-4">{{ copy.path }}
            <GcRemoteDirectoryPathField
              ref="pathField" v-model="path" :disabled="connections.connecting" :invalid="invalid('path')"
              :described-by="describedBy('path')" :placeholder="copy.pathPlaceholder" data-ui="remote-connect.path"
              :coordinates="pathFieldCoordinates"
            />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.label }}
            <input
              :value="label" type="text" required :placeholder="copy.labelPlaceholder" :disabled="connections.connecting"
              @input="onLabelInput"
              data-ui="remote-connect.label" :aria-invalid="invalid('label')" :aria-describedby="describedBy('label')"
              class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <p v-if="connections.validationFailure !== null || consentFailureCode !== null" role="alert" data-ui="remote-connect.error" class="text-gc-12 text-red">{{ errorMessage }}</p>
          <GcMessageRelay v-else-if="errorMessage !== null" :message="errorMessage" />
          <button v-if="consentFailureCode !== null" type="button" data-ui="remote-connect.review-consent" class="self-start text-gc-12 text-ac" @click="openConsent">{{ copy.reviewApproval }}</button>
          <div class="flex gap-gc-8">
            <button type="button" data-ui="remote-connect.cancel" :disabled="connections.connecting" class="rounded-gc-6 border border-bd p-gc-8 text-tx2" @click="close">{{ copy.cancel }}</button>
            <button
              type="submit" data-ui="remote-connect.submit" :disabled="connections.connecting"
              :aria-busy="connections.connecting"
              class="inline-flex items-center gap-gc-6 rounded-gc-6 bg-ac p-gc-8 text-on-accent disabled:opacity-50"
            >
              <GcIcon v-if="connections.connecting" name="spinner" size="control" class="animate-spin" />
              {{ connections.connecting ? copy.connecting : copy.connect }}
            </button>
          </div>
        </form>
      </section>

      <section v-else class="flex min-w-0 flex-col gap-gc-12" :aria-labelledby="manualHeadingId" data-ui="remote-connect.manual-step">
        <div class="flex items-center justify-between gap-gc-8">
          <h3 :id="manualHeadingId" class="text-gc-11 font-semibold uppercase tracking-gc-section text-tx3">{{ copy.manualEntryHeading }}</h3>
          <button type="button" data-ui="remote-connect.back-to-hosts" class="text-gc-11_5 text-ac" @click="backToHosts">{{ copy.backToHosts }}</button>
        </div>
        <p class="text-gc-11_5 text-tx2">{{ copy.unavailableHint }}</p>
        <form class="flex min-w-0 flex-col gap-gc-12" data-ui="remote-connect.form" @submit.prevent="submit">
          <p v-if="emptyCatalog" role="status" data-ui="remote-connect.catalog-empty" class="rounded-gc-6 border border-bd bg-elev p-gc-10 text-gc-12 text-tx2">
            {{ copy.catalogEmpty }}
          </p>
          <label class="flex flex-col gap-gc-4">{{ copy.host }}
            <input
              ref="manualHostInput" v-model.trim="manualHost" type="text" required :placeholder="copy.hostPlaceholder" :disabled="connections.connecting"
              data-ui="remote-connect.host" :aria-invalid="invalid('host')" :aria-describedby="describedBy('host')"
              class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.user }}
            <input
              v-model.trim="manualUser" type="text" :placeholder="copy.userPlaceholder" :disabled="connections.connecting"
              data-ui="remote-connect.user" :aria-invalid="invalid('user')" :aria-describedby="describedBy('user')"
              class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.port }}
            <input
              v-model.number="manualPort" type="number" :min="REMOTE_CONNECT_PORT.min" :max="REMOTE_CONNECT_PORT.max" :placeholder="copy.portPlaceholder" :disabled="connections.connecting"
              data-ui="remote-connect.port" :aria-invalid="invalid('port')" :aria-describedby="describedBy('port')"
              class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.path }}
            <GcRemoteDirectoryPathField
              ref="pathField" v-model="path" :disabled="connections.connecting" :invalid="invalid('path')"
              :described-by="describedBy('path')" :placeholder="copy.pathPlaceholder" data-ui="remote-connect.path"
              :coordinates="pathFieldCoordinates"
            />
          </label>
          <label class="flex flex-col gap-gc-4">{{ copy.label }}
            <input
              :value="label" type="text" required :placeholder="copy.labelPlaceholder" :disabled="connections.connecting"
              @input="onLabelInput"
              data-ui="remote-connect.label" :aria-invalid="invalid('label')" :aria-describedby="describedBy('label')"
              class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx"
            >
          </label>
          <p v-if="connections.validationFailure !== null || consentFailureCode !== null" role="alert" data-ui="remote-connect.error" class="text-gc-12 text-red">{{ errorMessage }}</p>
          <GcMessageRelay v-else-if="errorMessage !== null" :message="errorMessage" />
          <button v-if="consentFailureCode !== null" type="button" data-ui="remote-connect.review-consent" class="self-start text-gc-12 text-ac" @click="openConsent">{{ copy.reviewApproval }}</button>
          <div class="flex gap-gc-8">
            <button type="button" data-ui="remote-connect.cancel" :disabled="connections.connecting" class="rounded-gc-6 border border-bd p-gc-8 text-tx2" @click="close">{{ copy.cancel }}</button>
            <button
              type="submit" data-ui="remote-connect.submit" :disabled="connections.connecting"
              :aria-busy="connections.connecting"
              class="inline-flex items-center gap-gc-6 rounded-gc-6 bg-ac p-gc-8 text-on-accent disabled:opacity-50"
            >
              <GcIcon v-if="connections.connecting" name="spinner" size="control" class="animate-spin" />
              {{ connections.connecting ? copy.connecting : copy.connect }}
            </button>
          </div>
        </form>
      </section>
    </div>
  </GcModal>
  <GcRemoteConsentModal
    :open="showConsentModal" :target="consentTarget" :reapproval="consentReapproval"
    @approve="approveConsent" @decline="declineConsent"
  />
</template>
