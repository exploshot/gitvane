<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import {
  AGENT_TOOLING_COPY as copy, AGENT_TOOLING_SCOPE_OPTIONS,
  agentToolingFailureLabel, toolDecisionLabel,
} from '@/constants/agentTooling'
import { useAgentToolingStore } from '@/stores/agentTooling'
import { useMessagesStore } from '@/stores/messages'
import type { AgentRunId, GitVaneTool } from '@/types/generated/bindings'

const props = defineProps<{ repositoryPath: string; runId: AgentRunId }>()
const tooling = useAgentToolingStore()
const messages = useMessagesStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => tooling.loading,
  repoPath: () => props.repositoryPath, subject: () => copy.loading,
  failure: () => tooling.error === null ? null : agentToolingFailureLabel(tooling.error) })
watch(() => [tooling.error, tooling.previewError, tooling.auditError, tooling.scopeError, tooling.configurationError], failures => {
  for (const [index, failure] of failures.entries()) {
    if (failure === null) continue
    const text = agentToolingFailureLabel(failure)
    if (!messages.items.some(item => item.text === text)) messages.add({
      key: JSON.stringify([props.repositoryPath, props.runId, index, failure.refusal]),
      severity: 'error', source: copy.loading, text,
    })
  }
})
const selectedTools = ref<GitVaneTool[]>([])
const selectedServerId = ref('')

watch(() => [props.repositoryPath, props.runId] as const, ([path, runId]) => {
  selectedTools.value = []
  selectedServerId.value = ''
  void tooling.open(path, runId)
}, { immediate: true })
watch(() => tooling.preview, () => { selectedTools.value = [] })
onBeforeUnmount(() => { tooling.reset() })

const allowedTools = computed(() => tooling.preview?.policyDecisions.filter(row => row.decision === 'allowed').map(row => row.tool) ?? [])
const configuredServers = computed(() => tooling.configuration?.servers.filter(row => row.definition !== null) ?? [])
const orphanedServers = computed(() => tooling.configuration?.servers.filter(row => row.definition === null) ?? [])
const selectedServer = computed(() => tooling.configuration?.servers.find(row => row.serverId === selectedServerId.value))
const activationState = computed(() => {
  const server = selectedServer.value
  if (server === undefined || server.activation === null) return copy.activationUnknown
  if (server.definition === null) return server.activation.active ? copy.orphanedActive : copy.orphanedInactive
  if (server.activation.definitionDigest !== server.effectiveDigest) return copy.activationStale
  return server.activation.active ? copy.activationCurrent : copy.activationInactive
})

async function changeScope(event: Event): Promise<void> {
  const select = event.target as HTMLSelectElement
  const value = select.value
  const next = AGENT_TOOLING_SCOPE_OPTIONS.find(option => option === value)
  if (next !== undefined) await tooling.changeScope(next)
  if (tooling.scope !== null) select.value = tooling.scope
}

function toggleTool(tool: GitVaneTool, checked: boolean): void {
  selectedTools.value = checked ? [...selectedTools.value, tool] : selectedTools.value.filter(value => value !== tool)
}

function activate(active: boolean): void {
  const server = selectedServer.value
  if (server !== undefined) void tooling.setActivation(server.serverId, active)
}
</script>

<template>
  <section class="flex flex-col gap-gc-12" data-ui="agent-tooling.panel">
    <GcSectionHeader variant="panel" :title="copy.title" />
    <GcSurface variant="island" class="p-gc-14" data-ui="agent-tooling.scope">
      <GcFormField inline class="flex items-center gap-gc-8 text-gc-12 text-tx2" :label="copy.scope">
        
        <GcSelect v-if="tooling.scope !== null" :value="tooling.scope" :disabled="tooling.busy" data-ui="agent-tooling.scope-select"
          class="rounded border border-bd bg-bg text-tx1" @change="changeScope">
          <option v-for="option in AGENT_TOOLING_SCOPE_OPTIONS" :key="option" :value="option">{{ copy.scopeOptions[option] }}</option>
        </GcSelect>
      </GcFormField>
      <GcButton v-if="tooling.scopeError" size="row" @click="tooling.refreshScope()">{{ copy.retry }}</GcButton>
    </GcSurface>
    <GcSurface variant="island" class="p-gc-14" data-ui="agent-tooling.grant">
      <div class="flex items-center justify-between gap-gc-8">
        <GcSectionHeader variant="panel" as="h3" :title="copy.grant" />
        <GcButton size="row" :disabled="tooling.busy" @click="tooling.refreshPreview()">{{ copy.preview }}</GcButton>
      </div>
      <template v-if="tooling.preview">
        <dl class="break-all text-gc-12 text-tx2">
          <dt>{{ copy.role }}</dt><dd>{{ tooling.preview.roleTemplate.role }}</dd>
          <dt>{{ copy.server }}</dt><dd>{{ tooling.preview.server }}</dd>
          <dt>{{ copy.configurationDigest }}</dt><dd>{{ tooling.preview.configurationDigest }}</dd>
          <dt>{{ copy.fence }}</dt><dd>{{ tooling.preview.fence }}</dd>
        </dl>
        <GcEmptyState v-if="allowedTools.length === 0" icon="agents" :line="copy.noAllowedTools" />
        <ul>
          <li v-for="row in tooling.preview.policyDecisions" :key="row.tool" class="flex items-center gap-gc-8 py-gc-4 text-gc-12 text-tx2">
            <GcFormField :label="copy.tools[row.tool]" inline>
              <GcCheckbox v-if="row.decision === 'allowed'" :model-value="selectedTools.includes(row.tool)"
                :disabled="tooling.busy" :label="copy.tools[row.tool]" @update:model-value="toggleTool(row.tool, $event)" />
              
            </GcFormField>
            <span :data-ui="`agent-tooling.decision.${row.tool}`">{{ toolDecisionLabel(row.decision) }}</span>
          </li>
        </ul>
        <GcButton data-ui="agent-tooling.approve" :disabled="tooling.busy || selectedTools.length === 0"
          @click="tooling.approve(selectedTools)">{{ copy.approve }}</GcButton>
      </template>
      <p data-ui="agent-tooling.grant-state" class="mt-gc-8 text-gc-12 text-tx2">
        {{ tooling.grantState === 'current' ? copy.grantCurrent : tooling.grantState === 'stale' ? copy.grantStale
          : tooling.grantState === 'expired' ? copy.grantExpired : copy.grantUnavailable }}
      </p>
      <p v-if="tooling.grant" class="break-all text-gc-11_5 text-tx3">{{ copy.grantExpires }}: {{ tooling.grant.expiresAtMs }}</p>
    </GcSurface>
    <GcSurface variant="island" class="p-gc-14" data-ui="agent-tooling.activation">
      <GcSectionHeader variant="panel" as="h3" :title="copy.activation" />
      <p class="text-gc-12 text-tx3">{{ copy.activationDetail }}</p>
      <GcButton v-if="tooling.configurationError" size="row" @click="tooling.refreshConfiguration()">{{ copy.retry }}</GcButton>
      <GcFormField class="block text-gc-12 text-tx2" :label="copy.serverId">
        <GcSelect v-model="selectedServerId" :disabled="tooling.busy || (configuredServers.length === 0 && orphanedServers.length === 0)"
          class="w-full rounded border border-bd bg-bg text-tx1" data-ui="agent-tooling.server-select">
          <option value="">{{ copy.selectServer }}</option>
          <option v-for="server in configuredServers" :key="server.serverId" :value="server.serverId">{{ server.serverId }}</option>
          <option v-for="server in orphanedServers" :key="server.serverId" :value="server.serverId">{{ server.serverId }}</option>
        </GcSelect>
      </GcFormField>
      <GcEmptyState v-if="configuredServers.length === 0 && orphanedServers.length === 0 && !tooling.loading && !tooling.configurationError" icon="agents" :line="copy.noServers" />
      <p v-if="selectedServer?.definition" class="break-all text-gc-11_5 text-tx3" data-ui="agent-tooling.effective-digest">
        {{ copy.definitionDigest }}: {{ selectedServer.effectiveDigest }}
      </p>
      <p data-ui="agent-tooling.activation-state" class="break-all text-gc-12 text-tx2">
        {{ activationState }}
      </p>
      <p v-if="selectedServer?.activation" class="break-all text-gc-11_5 text-tx3" data-ui="agent-tooling.recorded-digest">
        {{ copy.recordedDefinitionDigest }}: {{ selectedServer.activation.definitionDigest }}
      </p>
      <div class="flex gap-gc-8">
        <GcButton data-ui="agent-tooling.activate" :disabled="tooling.busy || !selectedServer?.definition" @click="activate(true)">{{ copy.activate }}</GcButton>
        <GcButton data-ui="agent-tooling.deactivate" :disabled="tooling.busy || !selectedServer?.activation" @click="activate(false)">{{ copy.deactivate }}</GcButton>
      </div>
      <ul v-if="tooling.configuration" data-ui="agent-tooling.activations">
        <li v-for="server in configuredServers" :key="server.serverId" class="break-all text-gc-12 text-tx2">
          {{ server.serverId }}: {{ server.activation === null ? copy.activationUnknown
            : server.activation.definitionDigest !== server.effectiveDigest ? copy.activationStale
              : server.activation.active ? copy.activationCurrent : copy.activationInactive }}
          <span v-if="server.activation"> · {{ copy.recordedDefinitionDigest }}: {{ server.activation.definitionDigest }}</span>
        </li>
      </ul>
      <GcSectionHeader v-if="orphanedServers.length > 0" variant="eyebrow" as="h4" :title="copy.orphanedActivations" />
      <ul v-if="orphanedServers.length > 0" data-ui="agent-tooling.orphaned-activations">
        <li v-for="server in orphanedServers" :key="server.serverId" class="break-all text-gc-12 text-tx2">
          {{ server.serverId }}: {{ server.activation?.active ? copy.orphanedActive : copy.orphanedInactive }}
          <span v-if="server.activation"> · {{ copy.recordedDefinitionDigest }}: {{ server.activation.definitionDigest }}</span>
        </li>
      </ul>
    </GcSurface>
    <GcSurface variant="island" class="p-gc-14" data-ui="agent-tooling.audit">
      <div class="flex items-center justify-between gap-gc-8">
        <GcSectionHeader variant="panel" as="h3" :title="copy.audit" />
        <GcButton size="row" :disabled="tooling.busy" @click="tooling.refreshCalls()">{{ copy.auditRefresh }}</GcButton>
      </div>
      <p class="text-gc-12 text-tx3">{{ copy.argumentsHidden }}</p>
      <GcEmptyState v-if="tooling.calls.length === 0" icon="agents" :line="copy.auditEmpty" />
      <ol v-else class="divide-y divide-bd">
        <li v-for="call in tooling.calls" :key="call.sequence" class="break-all py-gc-8 text-gc-12 text-tx2">
          <p>{{ call.sequence }} · {{ call.server }} · {{ call.tool }} · {{ toolDecisionLabel(call.decision) }}</p>
          <p>{{ copy.argumentDigest }}: {{ call.argumentSha256 }}</p>
          <p>{{ copy.resultDigest }}: {{ call.resultSha256 === null ? copy.noResult : call.resultSha256 }}</p>
          <p>{{ copy.elapsed }}: {{ call.elapsedMs }}</p>
        </li>
      </ol>
    </GcSurface>
    <GcSurface variant="island" class="p-gc-14" data-ui="agent-tooling.proposals">
      <GcSectionHeader variant="panel" as="h3" :title="copy.proposal" />
      <p class="text-gc-12 text-tx3">{{ copy.proposalDetail }}</p>
    </GcSurface>
  </section>
</template>
