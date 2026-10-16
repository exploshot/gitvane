<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { PROVIDER_COPY as copy, PROVIDER_ENDPOINTS, PROVIDER_SIGN_IN_ACTIVE, PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS } from '@/constants/providers'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { useProvidersStore } from '@/stores/providers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile, ProviderSignInState, ProviderTokenKind } from '@/types/generated/bindings'

const props = defineProps<{ busy: boolean }>()
const emit = defineEmits<{ connect: [request: ProviderConnectRequest] }>()
const providers = useProvidersStore()
const backgroundTasks = useBackgroundTasksStore()
const kind = ref<ProviderKind>('gitHub')
const deployment = ref<ProviderDeployment>('cloud')
const apiOrigin = ref<string>(PROVIDER_ENDPOINTS.gitHub.api)
const webOrigin = ref<string>(PROVIDER_ENDPOINTS.gitHub.web)
const token = ref('')
const tokenKind = ref<ProviderTokenKind>('personalAccess')
const proxy = ref('')
const trustedRootPem = ref('')
const scopeProfile = ref<ProviderScopeProfile>('full')

const status = computed(() => providers.signIn)
const signingIn = computed(() => providers.signingIn)
useBackgroundStatusTask({ kind: 'component-progress', active: () => signingIn.value,
  subject: () => copy.signInTitle })
const githubReady = computed(() => providers.signInConfigured('gitHub'))
const gitlabReady = computed(() => providers.signInConfigured('gitLab'))
const blocked = computed(() => props.busy || signingIn.value)
const configured = computed(() => githubReady.value || gitlabReady.value)
const stateCopy = computed(() => {
  switch (status.value?.state) {
    case 'opening': return copy.signInOpening
    case 'waiting': return copy.signInWaiting
    case 'exchanging': return copy.signInExchanging
    case 'connected': return copy.signInConnected
    case 'cancelled': return copy.signInCancelled
    default: return null
  }
})
const expired = computed(() => status.value?.state === 'expired')

const copyState = ref<'idle' | 'copied'>('idle')
let copiedForCode: string | null = null

const now = ref(Date.now())
const deadlineAt = ref<number | null>(null)
let countdownTimer: ReturnType<typeof setInterval> | undefined
const remainingSeconds = computed(() => (
  deadlineAt.value === null ? null : Math.max(0, Math.ceil((deadlineAt.value - now.value) / MILLISECONDS_PER_SECOND))
))

function stopCountdown(): void {
  if (countdownTimer !== undefined) { clearInterval(countdownTimer); countdownTimer = undefined }
  deadlineAt.value = null
}

function startCountdown(seconds: number): void {
  now.value = Date.now()
  deadlineAt.value = now.value + seconds * MILLISECONDS_PER_SECOND
  if (countdownTimer === undefined) {
    countdownTimer = setInterval(() => { now.value = Date.now() }, PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS)
  }
}

async function copyUserCode(code: string): Promise<void> {
  try {
    await writeText(code)
    if (copiedForCode === code) {
      copyState.value = 'copied'
      backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: null,
        subject: copy.signInTitle, identityKey: 'copy-sign-in-code' })
    }
  } catch {
    if (copiedForCode === code) backgroundTasks.recordFailure({ kind: 'component-progress',
      subject: copy.signInTitle, identityKey: 'copy-sign-in-code' }, copy.signInCopyFailed, null)
  }
}

function copyCodeManually(): void {
  const code = status.value?.userCode
  if (code === null || code === undefined) return
  copiedForCode = code
  void copyUserCode(code)
}

function isActiveSignInState(state: ProviderSignInState): boolean {
  return (PROVIDER_SIGN_IN_ACTIVE as readonly string[]).includes(state)
}

watch(() => status.value?.userCode ?? null, (code) => {
  if (code === null) { copyState.value = 'idle'; copiedForCode = null; return }
  if (code === copiedForCode) return
  copiedForCode = code
  copyState.value = 'idle'
  void copyUserCode(code)
})

watch(() => status.value?.expiresInSeconds ?? null, (seconds) => {
  if (seconds === null) { stopCountdown(); return }
  startCountdown(seconds)
})

watch(() => status.value?.state ?? null, (state) => {
  if (state !== null && !isActiveSignInState(state)) stopCountdown()
})

onMounted(() => { void providers.loadOAuthAvailability() })
onUnmounted(() => { void providers.cancelSignIn(); stopCountdown() })

watch([kind, deployment], () => {
  apiOrigin.value = deployment.value === 'cloud' ? PROVIDER_ENDPOINTS[kind.value].api : ''
  webOrigin.value = deployment.value === 'cloud' ? PROVIDER_ENDPOINTS[kind.value].web : ''
})

async function signIn(provider: ProviderKind): Promise<void> {
  if (signingIn.value) await providers.cancelSignIn()
  await providers.startSignIn(provider, provider === 'gitLab' ? scopeProfile.value : 'full')
}

function retrySignIn(): void {
  const current = status.value
  if (current === null) return
  void signIn(current.kind)
}

function connect(): void {
  if (blocked.value || !token.value.trim() || !apiOrigin.value.trim() || !webOrigin.value.trim()) return
  const request: ProviderConnectRequest = { kind: kind.value, deployment: deployment.value,
    apiOrigin: apiOrigin.value.trim(), webOrigin: webOrigin.value.trim(), token: token.value.trim(), tokenKind: tokenKind.value,
    proxy: proxy.value.trim() || null, trustedRootPem: trustedRootPem.value.trim() || null }
  token.value = ''
  emit('connect', request)
}
</script>

<template>
  <section class="provider-connect">
    <GcSectionHeader variant="panel" :title="copy.signInTitle" />
    <p class="provider-help">{{ copy.signInHelp }}</p>
    <template v-if="configured">
      <GcFormField class="provider-scope" :label="copy.signInScopeLabel">
        <GcSelect v-model="scopeProfile" :disabled="busy || signingIn">
          <option value="full">{{ copy.signInFull }}</option>
          <option value="readOnly">{{ copy.signInReadOnly }}</option>
        </GcSelect>
      </GcFormField>
      <div class="provider-sign-in">
        <GcButton variant="primary" :disabled="busy || signingIn || !githubReady" @click="signIn('gitHub')">{{ copy.signInGithub }}</GcButton>
        <GcButton variant="primary" :disabled="busy || signingIn || !gitlabReady" @click="signIn('gitLab')">{{ copy.signInGitlab }}</GcButton>
      </div>
    </template>

    <div v-if="status" class="provider-attempt" role="status">
      <p v-if="stateCopy && !signingIn">{{ stateCopy }}</p>
      <template v-if="status.userCode">
        <p class="provider-code-help">{{ copy.signInCode }}</p>
        <div class="provider-code-row">
          <p class="provider-code">{{ status.userCode }}</p>
          <GcButton size="row" @click="copyCodeManually">{{ copy.signInCopyCode }}</GcButton>
        </div>
        <p class="provider-help provider-code-status" role="status">
          {{ copyState === 'copied' ? copy.signInCopied : copy.signInCodeHelp }}
        </p>
      </template>
      <div v-if="status.verificationUrl" class="provider-verification-row">
        <p class="provider-verification">{{ copy.signInLink }}: <code>{{ status.verificationUrl }}</code></p>
        <GcButton size="row" @click="providers.openVerificationPage()">{{ copy.signInOpenVerification }}</GcButton>
      </div>
      <p v-if="remainingSeconds !== null" class="provider-help provider-expires">{{ copy.signInExpires }} {{ remainingSeconds }}{{ copy.signInSeconds }}</p>
      <GcButton v-if="expired" :disabled="busy || signingIn" @click="retrySignIn">{{ copy.signInRetry }}</GcButton>
      <GcButton v-else-if="signingIn" :disabled="busy || providers.signInCancelling" @click="providers.cancelSignIn()">{{ copy.signInCancel }}</GcButton>
    </div>
    <details class="provider-advanced">
      <summary>{{ copy.advanced }}</summary>
      <form class="provider-token" @submit.prevent="connect">
        <div class="provider-form-grid">
          <GcFormField :label="copy.provider">
            <GcSelect v-model="kind" :disabled="blocked"><option value="gitHub">{{ copy.github }}</option><option value="gitLab">{{ copy.gitlab }}</option></GcSelect>
          </GcFormField>
          <GcFormField :label="copy.hosting">
            <GcSelect v-model="deployment" :disabled="blocked"><option value="cloud">{{ copy.cloud }}</option><option value="selfHosted">{{ copy.selfHosted }}</option></GcSelect>
          </GcFormField>
          <GcFormField required :label="copy.apiOrigin"><GcTextInput v-model="apiOrigin" :disabled="blocked" type="url" required spellcheck="false" /></GcFormField>
          <GcFormField required :label="copy.webOrigin"><GcTextInput v-model="webOrigin" :disabled="blocked" type="url" required spellcheck="false" /></GcFormField>
          <GcFormField :label="copy.tokenKind">
            <GcSelect v-model="tokenKind" :disabled="blocked"><option value="personalAccess">{{ copy.personal }}</option><option value="oAuth">{{ copy.oauth }}</option></GcSelect>
          </GcFormField>
          <GcFormField required :label="copy.token"><GcTextInput v-model="token" :disabled="blocked" type="password" autocomplete="off" maxlength="4096" required spellcheck="false" /></GcFormField>
        </div>
        <p class="provider-help">{{ copy.tokenHelp }}</p>
        <details>
          <summary>{{ copy.transport }}</summary>
          <GcFormField :label="copy.proxy"><GcTextInput v-model="proxy" :disabled="blocked" type="url" spellcheck="false" /></GcFormField>
          <GcFormField :label="copy.ca"><GcTextarea v-model="trustedRootPem" :disabled="blocked" rows="4" spellcheck="false" /></GcFormField>
        </details>
        <GcButton :disabled="blocked || !token.trim() || !apiOrigin.trim() || !webOrigin.trim()" @click="connect">{{ busy ? copy.loading : copy.connect }}</GcButton>
      </form>
    </details>
  </section>
</template>

<style scoped>
.provider-connect { display: grid; gap: 16px; max-width: 740px; padding: 24px; }
.provider-sign-in { display: flex; gap: 12px; flex-wrap: wrap; }
.provider-scope { max-width: 320px; }
.provider-form-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 14px; }
label { display: grid; gap: 6px; font-size: 12px; }
input, select, textarea { width: 100%; border: 1px solid var(--gc-bd); border-radius: 7px; background: var(--gc-panel); color: var(--gc-tx); padding: 9px 10px; }
input:focus, select:focus, textarea:focus { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.provider-help { color: var(--gc-tx3); font-size: 12px; line-height: 1.6; }
.provider-unavailable { border: 1px solid var(--gc-bd); border-left: 3px solid var(--gc-ac); border-radius: 8px; padding: 12px 14px; font-size: 12px; }
.provider-attempt { display: grid; gap: 10px; justify-items: start; border: 1px solid var(--gc-bd); border-radius: 8px; padding: 14px 16px; font-size: 13px; }
.provider-code-row { display: flex; align-items: center; gap: 10px; }
.provider-code { font-family: var(--gc-mono, monospace); font-size: 22px; letter-spacing: 3px; user-select: all; }
.provider-code-help { color: var(--gc-tx3); font-size: 12px; }
.provider-verification code { overflow-wrap: anywhere; font-size: 12px; }
.provider-verification-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
.provider-advanced, details { display: grid; gap: 12px; font-size: 12px; }
.provider-token { display: grid; gap: 16px; }
details label { margin-top: 12px; }
summary { cursor: pointer; }
@media (max-width: 680px) { .provider-form-grid { grid-template-columns: 1fr; } }
</style>
