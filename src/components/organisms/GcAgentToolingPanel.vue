<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import {
  AGENT_TOOLING_COPY as copy, AGENT_TOOLING_SCOPE_OPTIONS,
  agentToolingFailureLabel, toolDecisionLabel,
} from '@/constants/agentTooling'
import { useAgentToolingStore } from '@/stores/agentTooling'
import type { AgentRunId, GitVaneTool } from '@/types/generated/bindings'

const props = defineProps<{ repositoryPath: string; runId: AgentRunId }>()
const tooling = useAgentToolingStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => tooling.loading,
  repoPath: () => props.repositoryPath, subject: () => copy.loading,
  failure: () => tooling.error === null ? null : agentToolingFailureLabel(tooling.error) })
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

function toggleTool(tool: GitVaneTool, event: Event): void {
  const checked = (event.target as HTMLInputElement).checked
  selectedTools.value = checked ? [...selectedTools.value, tool] : selectedTools.value.filter(value => value !== tool)
}

function activate(active: boolean): void {
  const server = selectedServer.value
  if (server !== undefined) void tooling.setActivation(server.serverId, active)
}
</script>

<template>
  <section class="flex flex-col gap-gc-12" data-ui="agent-tooling.panel">
    <h2 class="text-gc-14 font-semibold text-tx1">{{ copy.title }}</h2>
    <p v-if="tooling.error" class="text-gc-12 text-tx3" role="alert" data-ui="agent-tooling.error">{{ agentToolingFailureLabel(tooling.error) }}</p>
    <GcCard class="p-gc-14" data-ui="agent-tooling.scope">
      <label class="flex items-center gap-gc-8 text-gc-12 text-tx2">
        {{ copy.scope }}
        <select v-if="tooling.scope !== null" :value="tooling.scope" :disabled="tooling.busy" data-ui="agent-tooling.scope-select"
          class="rounded border border-bd bg-bg text-tx1" @change="changeScope">
          <option v-for="option in AGENT_TOOLING_SCOPE_OPTIONS" :key="option" :value="option">{{ copy.scopeOptions[option] }}</option>
        </select>
        <span v-else>{{ copy.scopeUnavailable }}</span>
      </label>
      <p v-if="tooling.scopeError" role="alert">{{ agentToolingFailureLabel(tooling.scopeError) }}</p>
      <GcButton v-if="tooling.scopeError" size="row" @click="tooling.refreshScope()">{{ copy.retry }}</GcButton>
    </GcCard>
    <GcCard class="p-gc-14" data-ui="agent-tooling.grant">
      <div class="flex items-center justify-between gap-gc-8">
        <h3 class="text-gc-13 font-semibold text-tx2">{{ copy.grant }}</h3>
        <GcButton size="row" :disabled="tooling.busy" @click="tooling.refreshPreview()">{{ copy.preview }}</GcButton>
      </div>
      <p v-if="tooling.previewError" role="alert" data-ui="agent-tooling.preview-error">{{ copy.previewUnavailable }}: {{ agentToolingFailureLabel(tooling.previewError) }}</p>
      <template v-if="tooling.preview">
        <dl class="break-all text-gc-12 text-tx2">
          <dt>{{ copy.role }}</dt><dd>{{ tooling.preview.roleTemplate.role }}</dd>
          <dt>{{ copy.server }}</dt><dd>{{ tooling.preview.server }}</dd>
          <dt>{{ copy.configurationDigest }}</dt><dd>{{ tooling.preview.configurationDigest }}</dd>
          <dt>{{ copy.fence }}</dt><dd>{{ tooling.preview.fence }}</dd>
        </dl>
        <p v-if="allowedTools.length === 0">{{ copy.noAllowedTools }}</p>
        <ul>
          <li v-for="row in tooling.preview.policyDecisions" :key="row.tool" class="flex items-center gap-gc-8 py-gc-4 text-gc-12 text-tx2">
            <label>
              <input v-if="row.decision === 'allowed'" type="checkbox" :checked="selectedTools.includes(row.tool)"
                :disabled="tooling.busy" :aria-label="copy.tools[row.tool]" @change="toggleTool(row.tool, $event)" />
              {{ copy.tools[row.tool] }}
            </label>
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
    </GcCard>
    <GcCard class="p-gc-14" data-ui="agent-tooling.activation">
      <h3 class="text-gc-13 font-semibold text-tx2">{{ copy.activation }}</h3>
      <p class="text-gc-12 text-tx3">{{ copy.activationDetail }}</p>
      <p v-if="tooling.configurationError" role="alert" data-ui="agent-tooling.configuration-error">{{ agentToolingFailureLabel(tooling.configurationError) }}</p>
      <GcButton v-if="tooling.configurationError" size="row" @click="tooling.refreshConfiguration()">{{ copy.retry }}</GcButton>
      <label class="block text-gc-12 text-tx2">{{ copy.serverId }}
        <select v-model="selectedServerId" :disabled="tooling.busy || (configuredServers.length === 0 && orphanedServers.length === 0)"
          class="w-full rounded border border-bd bg-bg text-tx1" data-ui="agent-tooling.server-select">
          <option value="">{{ copy.selectServer }}</option>
          <option v-for="server in configuredServers" :key="server.serverId" :value="server.serverId">{{ server.serverId }}</option>
          <option v-for="server in orphanedServers" :key="server.serverId" :value="server.serverId">{{ server.serverId }}</option>
        </select>
      </label>
      <p v-if="configuredServers.length === 0 && orphanedServers.length === 0 && !tooling.loading && !tooling.configurationError">{{ copy.noServers }}</p>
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
      <h4 v-if="orphanedServers.length > 0" class="text-gc-12 text-tx2">{{ copy.orphanedActivations }}</h4>
      <ul v-if="orphanedServers.length > 0" data-ui="agent-tooling.orphaned-activations">
        <li v-for="server in orphanedServers" :key="server.serverId" class="break-all text-gc-12 text-tx2">
          {{ server.serverId }}: {{ server.activation?.active ? copy.orphanedActive : copy.orphanedInactive }}
          <span v-if="server.activation"> · {{ copy.recordedDefinitionDigest }}: {{ server.activation.definitionDigest }}</span>
        </li>
      </ul>
    </GcCard>
    <GcCard class="p-gc-14" data-ui="agent-tooling.audit">
      <div class="flex items-center justify-between gap-gc-8">
        <h3 class="text-gc-13 font-semibold text-tx2">{{ copy.audit }}</h3>
        <GcButton size="row" :disabled="tooling.busy" @click="tooling.refreshCalls()">{{ copy.auditRefresh }}</GcButton>
      </div>
      <p class="text-gc-12 text-tx3">{{ copy.argumentsHidden }}</p>
      <p v-if="tooling.auditError" role="alert">{{ copy.auditUnavailable }}: {{ agentToolingFailureLabel(tooling.auditError) }}</p>
      <p v-else-if="tooling.calls.length === 0">{{ copy.auditEmpty }}</p>
      <ol v-else class="divide-y divide-bd">
        <li v-for="call in tooling.calls" :key="call.sequence" class="break-all py-gc-8 text-gc-12 text-tx2">
          <p>{{ call.sequence }} · {{ call.server }} · {{ call.tool }} · {{ toolDecisionLabel(call.decision) }}</p>
          <p>{{ copy.argumentDigest }}: {{ call.argumentSha256 }}</p>
          <p>{{ copy.resultDigest }}: {{ call.resultSha256 === null ? copy.noResult : call.resultSha256 }}</p>
          <p>{{ copy.elapsed }}: {{ call.elapsedMs }}</p>
        </li>
      </ol>
    </GcCard>
    <GcCard class="p-gc-14" data-ui="agent-tooling.proposals">
      <h3 class="text-gc-13 font-semibold text-tx2">{{ copy.proposal }}</h3>
      <p class="text-gc-12 text-tx3">{{ copy.proposalDetail }}</p>
      <p class="text-gc-12 text-tx3">{{ copy.proposalUnavailable }}</p>
    </GcCard>
  </section>
</template>
