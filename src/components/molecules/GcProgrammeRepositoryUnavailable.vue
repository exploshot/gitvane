<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { useProgrammeRepositoryKind } from '@/composables/useProgrammeRepositoryKind'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import {
  PROGRAMME_REPOSITORY_ACTION_LABEL, PROGRAMME_UNAVAILABLE_PRESENTATION, programmeRepositoryPath,
} from '@/constants/programmeRepository'
import { useOpenRepositoryStore } from '@/stores/openRepository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useShellStore } from '@/stores/shell'
import type { ProgrammePr } from '@/types/generated/bindings'

const props = defineProps<{ pr: ProgrammePr }>()
const shell = useShellStore()
const connections = useRemoteConnectionsStore()
const { openPath } = useRepositoryNavigation()
const { openRepository, opening } = useOpenRepositoryStore().createSession()
const { kindFor } = useProgrammeRepositoryKind()
const kind = computed(() => kindFor(props.pr))
const presentation = computed(() => kind.value === null ? null : PROGRAMME_UNAVAILABLE_PRESENTATION[kind.value])
const busy = computed(() => presentation.value?.action === 'reconnect' ? connections.connecting : opening.value)

function runAction(): void {
  if (presentation.value === null) return
  const path = programmeRepositoryPath(props.pr)
  if (presentation.value.action === 'clone') shell.requestClone()
  else if (presentation.value.action === 'reconnect') {
    if (path !== null) void connections.reconnectAndOpen(path)
  } else if (path === null) void openRepository()
  else void openPath(path)
}
</script>

<template>
  <span v-if="presentation !== null" class="inline-flex min-w-0 flex-wrap items-center gap-gc-6">
    <GcStatusPill tone="warning" :label="presentation.label" data-ui="programme.repository-unavailable" :data-unavailable-kind="kind" />
    <GcButton size="sm" :disabled="busy" data-ui="programme.repository-action" :data-action="presentation.action" @click.stop="runAction">
      {{ PROGRAMME_REPOSITORY_ACTION_LABEL[presentation.action] }}
    </GcButton>
  </span>
</template>
