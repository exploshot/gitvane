<script setup lang="ts">
import { ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { PROVIDER_COPY as copy, PROVIDER_ENDPOINTS } from '@/constants/providers'
import type { ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderTokenKind } from '@/types/generated/bindings'

defineProps<{ busy: boolean }>()
const emit = defineEmits<{ connect: [request: ProviderConnectRequest] }>()
const kind = ref<ProviderKind>('gitHub')
const deployment = ref<ProviderDeployment>('cloud')
const apiOrigin = ref<string>(PROVIDER_ENDPOINTS.gitHub.api)
const webOrigin = ref<string>(PROVIDER_ENDPOINTS.gitHub.web)
const token = ref('')
const tokenKind = ref<ProviderTokenKind>('personalAccess')
const proxy = ref('')
const trustedRootPem = ref('')

watch([kind, deployment], () => {
  apiOrigin.value = deployment.value === 'cloud' ? PROVIDER_ENDPOINTS[kind.value].api : ''
  webOrigin.value = deployment.value === 'cloud' ? PROVIDER_ENDPOINTS[kind.value].web : ''
})

function connect(): void {
  if (!token.value.trim() || !apiOrigin.value.trim() || !webOrigin.value.trim()) return
  const request: ProviderConnectRequest = { kind: kind.value, deployment: deployment.value,
    apiOrigin: apiOrigin.value.trim(), webOrigin: webOrigin.value.trim(), token: token.value.trim(), tokenKind: tokenKind.value,
    proxy: proxy.value.trim() || null, trustedRootPem: trustedRootPem.value.trim() || null }
  token.value = ''
  emit('connect', request)
}
</script>

<template>
  <form class="provider-connect" @submit.prevent="connect">
    <h2>{{ copy.connectTitle }}</h2>
    <div class="provider-form-grid">
      <label>{{ copy.provider }}
        <select v-model="kind" :disabled="busy"><option value="gitHub">{{ copy.github }}</option><option value="gitLab">{{ copy.gitlab }}</option></select>
      </label>
      <label>{{ copy.hosting }}
        <select v-model="deployment" :disabled="busy"><option value="cloud">{{ copy.cloud }}</option><option value="selfHosted">{{ copy.selfHosted }}</option></select>
      </label>
      <label>{{ copy.apiOrigin }}<input v-model="apiOrigin" :disabled="busy" type="url" required spellcheck="false"></label>
      <label>{{ copy.webOrigin }}<input v-model="webOrigin" :disabled="busy" type="url" required spellcheck="false"></label>
      <label>{{ copy.tokenKind }}
        <select v-model="tokenKind" :disabled="busy"><option value="personalAccess">{{ copy.personal }}</option><option value="oAuth">{{ copy.oauth }}</option></select>
      </label>
      <label>{{ copy.token }}<input v-model="token" :disabled="busy" type="password" autocomplete="off" maxlength="4096" required spellcheck="false"></label>
    </div>
    <p class="provider-help">{{ copy.tokenHelp }}</p>
    <details>
      <summary>{{ copy.transport }}</summary>
      <label>{{ copy.proxy }}<input v-model="proxy" :disabled="busy" type="url" spellcheck="false"></label>
      <label>{{ copy.ca }}<textarea v-model="trustedRootPem" :disabled="busy" rows="4" spellcheck="false" /></label>
    </details>
    <GcButton variant="primary" :disabled="busy || !token.trim() || !apiOrigin.trim() || !webOrigin.trim()" @click="connect">{{ busy ? copy.loading : copy.connect }}</GcButton>
  </form>
</template>

<style scoped>
.provider-connect { display: grid; gap: 16px; max-width: 740px; padding: 24px; }
h2 { font-size: 16px; font-weight: 650; }
.provider-form-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 14px; }
label { display: grid; gap: 6px; font-size: 12px; }
input, select, textarea { width: 100%; border: 1px solid var(--gc-bd); border-radius: 7px; background: var(--gc-panel); color: var(--gc-tx); padding: 9px 10px; }
input:focus, select:focus, textarea:focus { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.provider-help { color: var(--gc-tx3); font-size: 12px; line-height: 1.6; }
details { display: grid; gap: 12px; font-size: 12px; }
details label { margin-top: 12px; }
summary { cursor: pointer; }
@media (max-width: 680px) { .provider-form-grid { grid-template-columns: 1fr; } }
</style>
