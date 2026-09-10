<script setup lang="ts">
import { computed, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { REMOTE_CONNECT_COPY as copy, REMOTE_CONNECT_FAILURE_COPY, REMOTE_CONNECT_PORT } from '@/constants/remoteConnect'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectDraft } from '@/stores/remoteConnections'

defineOptions({ inheritAttrs: false })

withDefaults(defineProps<{ showTrigger?: boolean }>(), { showTrigger: true })

const open = ref(false)
const host = ref('')
const user = ref('')
const port = ref(REMOTE_CONNECT_PORT.default)
const path = ref('')
const label = ref('')

const connections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()

const errorMessage = computed(() => {
  if (connections.validationFailure !== null) return connections.validationFailure.message
  if (connections.connectFailure !== null) return REMOTE_CONNECT_FAILURE_COPY[connections.connectFailure.code]
  return connections.connectError
})

function reset(): void {
  host.value = ''
  user.value = ''
  port.value = REMOTE_CONNECT_PORT.default
  path.value = ''
  label.value = ''
}

function show(): void {
  open.value = true
}

function close(): void {
  if (connections.connecting) return
  open.value = false
}

async function submit(): Promise<void> {
  const draft: RemoteConnectDraft = { host: host.value, user: user.value, port: port.value, path: path.value, label: label.value }
  const catalog = await connections.connect(draft)
  if (catalog === null) return
  const binding = catalog.repositories[0]
  if (binding === undefined) return
  reset()
  open.value = false
  await navigation.openPath(binding.endpoint)
}

defineExpose({ show, close })
</script>

<template>
  <GcButton v-if="showTrigger" v-bind="$attrs" data-ui="remote-connect.trigger" :title="copy.triggerLabel" :aria-label="copy.triggerLabel" @click="show">
    <GcIcon name="remote" size="control" />
    {{ copy.trigger }}
  </GcButton>
  <GcModal :open="open" :title="copy.dialogTitle" @close="close">
    <form class="flex min-w-0 flex-col gap-gc-12" data-ui="remote-connect.form" @submit.prevent="submit">
      <p class="text-gc-11_5 text-tx2">{{ copy.unavailableHint }}</p>
      <label class="flex flex-col gap-gc-4">{{ copy.host }}
        <input v-model.trim="host" type="text" required :placeholder="copy.hostPlaceholder" :disabled="connections.connecting" data-ui="remote-connect.host" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
      </label>
      <label class="flex flex-col gap-gc-4">{{ copy.user }}
        <input v-model.trim="user" type="text" :placeholder="copy.userPlaceholder" :disabled="connections.connecting" data-ui="remote-connect.user" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
      </label>
      <label class="flex flex-col gap-gc-4">{{ copy.port }}
        <input v-model.number="port" type="number" required :min="REMOTE_CONNECT_PORT.min" :max="REMOTE_CONNECT_PORT.max" :disabled="connections.connecting" data-ui="remote-connect.port" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
      </label>
      <label class="flex flex-col gap-gc-4">{{ copy.path }}
        <input v-model.trim="path" type="text" required :placeholder="copy.pathPlaceholder" :disabled="connections.connecting" data-ui="remote-connect.path" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
      </label>
      <label class="flex flex-col gap-gc-4">{{ copy.label }}
        <input v-model.trim="label" type="text" required :placeholder="copy.labelPlaceholder" :disabled="connections.connecting" data-ui="remote-connect.label" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx">
      </label>
      <p v-if="errorMessage !== null" role="alert" data-ui="remote-connect.error" class="text-gc-12 text-red">{{ errorMessage }}</p>
      <div class="flex gap-gc-8">
        <button type="button" data-ui="remote-connect.cancel" :disabled="connections.connecting" class="rounded-gc-6 border border-bd p-gc-8 text-tx2" @click="close">{{ copy.cancel }}</button>
        <button type="submit" data-ui="remote-connect.submit" :disabled="connections.connecting" class="rounded-gc-6 bg-ac p-gc-8 text-tx disabled:opacity-50">{{ connections.connecting ? copy.connecting : copy.connect }}</button>
      </div>
    </form>
  </GcModal>
</template>
