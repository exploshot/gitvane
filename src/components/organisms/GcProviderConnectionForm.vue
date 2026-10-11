<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { PROVIDER_COPY as copy, PROVIDER_ENDPOINTS, PROVIDER_SIGN_IN_ACTIVE, PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile, ProviderSignInState, ProviderTokenKind } from '@/types/generated/bindings'

const props = defineProps<{ busy: boolean }>()
const emit = defineEmits<{ connect: [request: ProviderConnectRequest] }>()
const providers = useProvidersStore()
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
  subject: () => copy.signInTitle,
  failure: () => providers.error })
const githubReady = computed(() => providers.signInConfigured('gitHub'))
const gitlabReady = computed(() => providers.signInConfigured('gitLab'))
const unavailableProviders = computed(() => providers.availability?.providers.filter((entry) => !entry.configured) ?? [])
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
const browserFailed = computed(() => status.value?.failure?.code === 'browserLaunchFailed')
const accountInUse = computed(() => status.value?.failure?.code === 'accountInUse')
const expired = computed(() => status.value?.state === 'expired')

const copyState = ref<'idle' | 'copied' | 'failed'>('idle')
let copiedForCode: string | null = null

const now = ref(Date.now())
const deadlineAt = ref<number | null>(null)
let countdownTimer: ReturnType<typeof setInterval> | undefined
const remainingSeconds = computed(() => (
  deadlineAt.value === null ? null : Math.max(0, Math.ceil((deadlineAt.value - now.value) / 1000))
))

function stopCountdown(): void {
  if (countdownTimer !== undefined) { clearInterval(countdownTimer); countdownTimer = undefined }
  deadlineAt.value = null
}

function startCountdown(seconds: number): void {
  now.value = Date.now()
  deadlineAt.value = now.value + seconds * 1000
  if (countdownTimer === undefined) {
    countdownTimer = setInterval(() => { now.value = Date.now() }, PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS)
  }
}

async function copyUserCode(code: string): Promise<void> {
  try {
    await writeText(code)
    if (copiedForCode === code) copyState.value = 'copied'
  } catch {
    if (copiedForCode === code) copyState.value = 'failed'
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
    <h2>{{ copy.signInTitle }}</h2>
    <p class="provider-help">{{ copy.signInHelp }}</p>
    <template v-if="configured">
      <label class="provider-scope">{{ copy.signInScopeLabel }}
        <select v-model="scopeProfile" :disabled="busy || signingIn">
          <option value="full">{{ copy.signInFull }}</option>
          <option value="readOnly">{{ copy.signInReadOnly }}</option>
        </select>
      </label>
      <div class="provider-sign-in">
        <GcButton variant="primary" :disabled="busy || signingIn || !githubReady" @click="signIn('gitHub')">{{ copy.signInGithub }}</GcButton>
        <GcButton variant="primary" :disabled="busy || signingIn || !gitlabReady" @click="signIn('gitLab')">{{ copy.signInGitlab }}</GcButton>
      </div>
    </template>
    <p v-else class="provider-unavailable" role="status">{{ copy.signInUnavailable }} {{ copy.signInUnavailableHelp }}</p>
    <p v-for="entry in unavailableProviders" :key="entry.kind" class="provider-help">{{ entry.kind === 'gitHub' ? copy.github : copy.gitlab }}: {{ entry.configurationError ?? copy.signInUnavailable }}</p>
    <div v-if="status" class="provider-attempt" role="status">
      <p v-if="stateCopy && !signingIn">{{ stateCopy }}</p>
      <template v-if="status.userCode">
        <p class="provider-code-help">{{ copy.signInCode }}</p>
        <div class="provider-code-row">
          <p class="provider-code">{{ status.userCode }}</p>
          <GcButton size="row" @click="copyCodeManually">{{ copy.signInCopyCode }}</GcButton>
        </div>
        <p class="provider-help provider-code-status" role="status">
          {{ copyState === 'copied' ? copy.signInCopied : copyState === 'failed' ? copy.signInCopyFailed : copy.signInCodeHelp }}
        </p>
      </template>
      <div v-if="status.verificationUrl" class="provider-verification-row">
        <p class="provider-verification">{{ copy.signInLink }}: <code>{{ status.verificationUrl }}</code></p>
        <GcButton size="row" @click="providers.openVerificationPage()">{{ copy.signInOpenVerification }}</GcButton>
      </div>
      <GcMessageRelay v-if="providers.verificationOpenError" :message="providers.verificationOpenError" />
      <p v-if="browserFailed" class="provider-help">{{ copy.signInBrowserFailed }}</p>
      <p v-if="accountInUse" class="provider-help provider-account-in-use">{{ copy.signInAccountInUse }}</p>
      <p v-if="expired" class="provider-help provider-expired">{{ copy.signInExpired }}</p>
      <p v-else-if="remainingSeconds !== null" class="provider-help provider-expires">{{ copy.signInExpires }} {{ remainingSeconds }}{{ copy.signInSeconds }}</p>
      <GcButton v-if="expired" :disabled="busy || signingIn" @click="retrySignIn">{{ copy.signInRetry }}</GcButton>
      <GcButton v-else-if="signingIn" :disabled="busy || providers.signInCancelling" @click="providers.cancelSignIn()">{{ copy.signInCancel }}</GcButton>
    </div>
    <details class="provider-advanced">
      <summary>{{ copy.advanced }}</summary>
      <form class="provider-token" @submit.prevent="connect">
        <div class="provider-form-grid">
          <label>{{ copy.provider }}
            <select v-model="kind" :disabled="blocked"><option value="gitHub">{{ copy.github }}</option><option value="gitLab">{{ copy.gitlab }}</option></select>
          </label>
          <label>{{ copy.hosting }}
            <select v-model="deployment" :disabled="blocked"><option value="cloud">{{ copy.cloud }}</option><option value="selfHosted">{{ copy.selfHosted }}</option></select>
          </label>
          <label>{{ copy.apiOrigin }}<input v-model="apiOrigin" :disabled="blocked" type="url" required spellcheck="false"></label>
          <label>{{ copy.webOrigin }}<input v-model="webOrigin" :disabled="blocked" type="url" required spellcheck="false"></label>
          <label>{{ copy.tokenKind }}
            <select v-model="tokenKind" :disabled="blocked"><option value="personalAccess">{{ copy.personal }}</option><option value="oAuth">{{ copy.oauth }}</option></select>
          </label>
          <label>{{ copy.token }}<input v-model="token" :disabled="blocked" type="password" autocomplete="off" maxlength="4096" required spellcheck="false"></label>
        </div>
        <p class="provider-help">{{ copy.tokenHelp }}</p>
        <details>
          <summary>{{ copy.transport }}</summary>
          <label>{{ copy.proxy }}<input v-model="proxy" :disabled="blocked" type="url" spellcheck="false"></label>
          <label>{{ copy.ca }}<textarea v-model="trustedRootPem" :disabled="blocked" rows="4" spellcheck="false" /></label>
        </details>
        <GcButton :disabled="blocked || !token.trim() || !apiOrigin.trim() || !webOrigin.trim()" @click="connect">{{ busy ? copy.loading : copy.connect }}</GcButton>
      </form>
    </details>
  </section>
</template>

<style scoped>
.provider-connect { display: grid; gap: 16px; max-width: 740px; padding: 24px; }
h2 { font-size: 16px; font-weight: 650; }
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
