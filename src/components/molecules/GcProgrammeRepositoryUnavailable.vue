<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import {
  PROGRAMME_REPOSITORY_ACTION_LABEL, PROGRAMME_UNAVAILABLE_PRESENTATION, programmeUnavailableKind,
} from '@/constants/programmeRepository'
import { useOpenRepositoryStore } from '@/stores/openRepository'
import { useShellStore } from '@/stores/shell'
import type { ProgrammeRepositoryState } from '@/types/generated/bindings'

const props = defineProps<{ state: ProgrammeRepositoryState }>()
const shell = useShellStore()
const { openRepository, opening } = useOpenRepositoryStore().createSession()
const kind = computed(() => programmeUnavailableKind(props.state))
const presentation = computed(() => kind.value === null ? null : PROGRAMME_UNAVAILABLE_PRESENTATION[kind.value])

function runAction(): void {
  if (presentation.value === null) return
  if (presentation.value.action === 'clone') shell.requestClone()
  else void openRepository()
}
</script>

<template>
  <span v-if="presentation !== null" class="inline-flex min-w-0 flex-wrap items-center gap-gc-6">
    <GcStatusPill tone="warning" :label="presentation.label" data-ui="programme.repository-unavailable" :data-unavailable-kind="kind" />
    <GcButton size="sm" :disabled="opening" data-ui="programme.repository-action" :data-action="presentation.action" @click.stop="runAction">
      {{ PROGRAMME_REPOSITORY_ACTION_LABEL[presentation.action] }}
    </GcButton>
  </span>
</template>
