<script setup lang="ts">
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { useRemoteDeploymentConsent } from '@/composables/useRemoteDeploymentConsent'
import { REMOTE_CONSENT_COPY as copy, remoteConsentCleanupCopy, remoteConsentPrepareErrorMessage, remoteContainedTaskAvailability, remoteDeploymentConsentKey, truncatedSha256 } from '@/constants/remoteDeploymentConsent'
import { UI_LOCALE } from '@/constants/locale'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { RemoteDeploymentTarget } from '@/types/generated/bindings'

const props = defineProps<{ open: boolean; target: RemoteDeploymentTarget | null; reapproval: boolean; contained?: boolean }>()
const emit = defineEmits<{ approve: []; decline: [] }>()

const { preparing, request, prepareError, prepare, invalidatePrepare, matchesRequest, granting, grantError, grant } = useRemoteDeploymentConsent()
const messages = useMessagesStore()
watch(request, preview => {
  if (preview?.resourceBundleStatus !== 'failedVerification') return
  messages.add({ key: `remote-consent:bundle:${props.target === null ? '' : remoteDeploymentConsentKey(props.target)}`,
    severity: 'error', source: copy.title, text: copy.containedFailedVerification })
})
watch(prepareError, error => {
  if (error !== null) useBackgroundTasksStore().recordFailure({ kind: 'component-progress',
    subject: copy.title, identityKey: props.target === null ? null : remoteDeploymentConsentKey(props.target),
    detail: error.message }, `${copy.prepareFailedPrefix}${remoteConsentPrepareErrorMessage(error)}`, null)
})
const digestFeedback = ref<Record<string, 'idle' | 'copied'>>({})
let approvalGeneration = 0

const title = computed(() => props.contained ? copy.containedTitle : props.reapproval ? copy.reapprovalTitle : copy.title)
const cleanupText = computed(() => request.value === null
  ? ''
  : props.contained ? copy.containedCleanup
    : remoteConsentCleanupCopy(request.value.stagingRemovedAfterLaunch, request.value.stagingMayRemainAfterInterruptedUpload))
const proxyCommand = computed(() => (request.value as (typeof request.value & { proxyCommand?: string | null }))?.proxyCommand ?? null)
const proxyJump = computed(() => (request.value as (typeof request.value & { proxyJump?: string | null }))?.proxyJump ?? null)
watch(grantError, error => {
  if (error !== null) messages.add({ key: `remote-consent:grant:${props.target === null ? '' : remoteDeploymentConsentKey(props.target)}`,
    severity: 'error', source: copy.title, text: `${copy.grantFailedPrefix}${error.message}` })
})

watch(() => props.open && props.target !== null
  ? JSON.stringify([props.target.schemaVersion, remoteDeploymentConsentKey(props.target)])
  : null, (key) => {
  approvalGeneration += 1
  digestFeedback.value = {}
  invalidatePrepare()
  if (key !== null && props.target !== null) void prepare(props.target, props.contained)
}, { immediate: true, flush: 'sync' })

async function retryPrepare(): Promise<void> {
  if (props.target !== null) await prepare(props.target, props.contained)
}

async function copyDigest(sha256: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(sha256)
    digestFeedback.value = { ...digestFeedback.value, [sha256]: 'copied' }
  } catch {
    useBackgroundTasksStore().recordFailure({ kind: 'component-progress', subject: copy.copyDigest,
      identityKey: sha256 }, copy.digestCopyFailed, null)
  }
}

function onDecline(): void {
  if (granting.value) return
  approvalGeneration += 1
  invalidatePrepare()
  emit('decline')
}

async function onApprove(): Promise<void> {
  if (granting.value || !props.open || !matchesRequest(props.target) || request.value === null
    || props.contained && (request.value.resourceBundleStatus !== 'available' || request.value.resources.length === 0)) return
  const approvedRequest = request.value
  const generation = approvalGeneration
  const granted = await grant(approvedRequest)
  if (granted === null || generation !== approvalGeneration || !props.open || request.value !== approvedRequest || !matchesRequest(props.target)) return
  emit('approve')
}
</script>

<template>
  <GcModal :open="open" :title="title" role="alertdialog" @close="onDecline">
    <div class="flex w-gc-392 max-w-full min-w-0 flex-col gap-gc-16" data-ui="remote-consent.body">
      <p data-ui="remote-consent.intro" class="text-gc-12_5 text-tx2">{{ contained ? copy.containedIntro : reapproval ? copy.reapprovalIntro : copy.firstApprovalIntro }}</p>

      <p v-if="preparing" role="status" data-ui="remote-consent.preparing" class="text-gc-12 text-tx2">{{ copy.preparing }}</p>

      <div v-else-if="prepareError !== null"><GcButton data-ui="remote-consent.retry" variant="secondary" @click="retryPrepare">{{ copy.retry }}</GcButton></div>

      <template v-else-if="request !== null">
        <p data-ui="remote-consent.contained-availability" role="status" class="text-gc-12 text-tx2">{{ remoteContainedTaskAvailability(request.resourceBundleStatus) }}</p>
        <section data-ui="remote-consent.destination" class="flex flex-col gap-gc-4">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.destinationHeading" />
          <dl class="grid grid-cols-[auto_1fr] gap-x-gc-8 gap-y-gc-2 text-gc-12_5">
            <dt class="text-tx3">{{ copy.host }}</dt><dd data-ui="remote-consent.host" class="text-tx">{{ request.host }}</dd>
            <dt class="text-tx3">{{ copy.user }}</dt><dd data-ui="remote-consent.user" class="text-tx">{{ request.user ?? copy.defaultUser }}</dd>
            <dt class="text-tx3">{{ copy.port }}</dt><dd data-ui="remote-consent.port" class="text-tx">{{ request.port === SSH_CONFIG_PORT ? copy.configuredPort : request.port }}</dd>
            <template v-if="proxyCommand"><dt class="text-tx3">{{ copy.proxyCommand }}</dt><dd data-ui="remote-consent.proxy-command" class="break-all font-mono text-tx">{{ proxyCommand }}</dd></template>
            <template v-if="proxyJump"><dt class="text-tx3">{{ copy.proxyJump }}</dt><dd data-ui="remote-consent.proxy-jump" class="break-all font-mono text-tx">{{ proxyJump }}</dd></template>
          </dl>
        </section>

        <section v-if="!contained" data-ui="remote-consent.staging" class="flex flex-col gap-gc-4">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.stagingHeading" />
          <dl class="grid grid-cols-[auto_1fr] gap-x-gc-8 gap-y-gc-2 text-gc-12_5">
            <dt class="text-tx3">{{ copy.stagingPath }}</dt><dd data-ui="remote-consent.staging-path" class="font-mono text-tx">{{ request.remoteStagingPath }}</dd>
            <dt class="text-tx3">{{ copy.executableName }}</dt><dd data-ui="remote-consent.executable-name" class="font-mono text-tx">{{ request.remoteExecutableName }}</dd>
            <dt class="text-tx3">{{ copy.runtimePath }}</dt><dd data-ui="remote-consent.runtime-path" class="font-mono text-tx">{{ request.remoteRuntimePath }}</dd>
          </dl>
          <p v-if="request.runsAsInvokingSshUser" data-ui="remote-consent.runs-as-user" class="text-gc-12 text-tx2">{{ copy.runsAsUser }}</p>
        </section>

        <section data-ui="remote-consent.artifacts" class="flex flex-col gap-gc-8">
          <GcSectionHeader variant="eyebrow" as="h3" :title="contained ? copy.installedDaemonHeading : copy.artifactsHeading" />
          <GcSurface v-for="artifact in request.artifacts" :key="artifact.target" data-ui="remote-consent.artifact" padding="sm" class="flex flex-col gap-gc-2">
            <dl class="grid grid-cols-[auto_1fr] gap-x-gc-8 gap-y-gc-2 text-gc-12_5">
              <dt class="text-tx3">{{ copy.artifactTarget }}</dt><dd data-ui="remote-consent.artifact-target" class="text-tx">{{ artifact.target }}</dd>
              <dt class="text-tx3">{{ copy.artifactVersion }}</dt><dd data-ui="remote-consent.artifact-version" class="text-tx">{{ artifact.binaryVersion }}</dd>
              <dt class="text-tx3">{{ copy.artifactProtocol }}</dt><dd class="text-tx">{{ artifact.protocolVersion }}</dd>
              <dt class="text-tx3">{{ copy.artifactDigest }}</dt>
              <dd class="flex min-w-0 items-center gap-gc-6">
                <code :title="artifact.sha256" data-ui="remote-consent.artifact-digest" class="truncate font-mono text-tx">{{ truncatedSha256(artifact.sha256) }}</code>
                <GcButton size="iconSmall" variant="mutedIcon"
                  type="button" data-ui="remote-consent.copy-digest" :aria-label="`${copy.copyDigest}: ${artifact.sha256}`"
                 
                  @click="copyDigest(artifact.sha256)"
                >
                  <GcIcon :name="digestFeedback[artifact.sha256] === 'copied' ? 'check' : 'copy'" size="tiny" />
                </GcButton>
                <span v-if="digestFeedback[artifact.sha256] === 'copied'" role="status" class="text-gc-10 text-tx3">{{ copy.digestCopied }}</span>
              </dd>
              <dt class="text-tx3">{{ copy.artifactSize }}</dt><dd class="text-tx">{{ artifact.byteLength.toLocaleString(UI_LOCALE) }} {{ copy.bytesSuffix }}</dd>
            </dl>
          </GcSurface>
        </section>

        <section v-if="request.resources.length > 0" data-ui="remote-consent.resources" class="flex flex-col gap-gc-8">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.resourcesHeading" />
          <GcSurface v-for="resource in request.resources" :key="resource.path" data-ui="remote-consent.resource" padding="sm">
            <dl class="grid grid-cols-[auto_1fr] gap-x-gc-8 gap-y-gc-2 text-gc-12_5">
              <dt class="text-tx3">{{ copy.resourcePath }}</dt><dd class="break-all font-mono text-tx">{{ resource.path }}</dd>
              <dt class="text-tx3">{{ copy.artifactDigest }}</dt><dd :title="resource.sha256" class="truncate font-mono text-tx">{{ truncatedSha256(resource.sha256) }}</dd>
              <dt class="text-tx3">{{ copy.artifactSize }}</dt><dd class="text-tx">{{ resource.byteLength.toLocaleString(UI_LOCALE) }} {{ copy.bytesSuffix }}</dd>
            </dl>
          </GcSurface>
        </section>

        <section data-ui="remote-consent.cleanup" class="flex flex-col gap-gc-4">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.cleanupHeading" />
          <p data-ui="remote-consent.cleanup-text" class="text-gc-12_5 text-tx2">{{ cleanupText }}</p>
        </section>
      </template>


    </div>
    <template #actions>
      <GcButton autofocus data-ui="remote-consent.decline" variant="secondary" :disabled="granting" :aria-label="copy.declineLabel" @click="onDecline">{{ copy.decline }}</GcButton>
      <GcButton
        data-ui="remote-consent.approve" variant="primary" :disabled="request === null || preparing || granting || !matchesRequest(target) || contained && (request.resourceBundleStatus !== 'available' || request.resources.length === 0)"
        :aria-busy="granting" :aria-label="copy.approve" @click="onApprove"
      >
        <GcIcon v-if="granting" name="spinner" size="control" class="animate-spin" />
        {{ granting ? copy.approving : copy.approve }}
      </GcButton>
    </template>
  </GcModal>
</template>
