<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { ISSUE_TRACKER_COPY as copy, ISSUE_TRACKER_LIMITS as limits } from '@/constants/issueTracker'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import type { TrackerConnection } from '@/types/generated/bindings'
const tracker = useIssueTrackerStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => tracker.loading,
  repoPath: () => tracker.repoPath, subject: () => copy.loading, failure: () => tracker.error })
const selectedId = ref('')
const label = ref('')
const baseUrl = ref('')
const token = ref('')
const validation = ref<string | null>(null)
const prefixDrafts = ref<Record<string, string>>({})
const savedPrefixDrafts = ref<Record<string, string>>({})
const existing = computed(() => tracker.connections.find(connection => connection.connectionId === selectedId.value))
function edit(connection: TrackerConnection | undefined): void {
  selectedId.value = connection?.connectionId ?? ''; label.value = connection?.label ?? ''
  baseUrl.value = connection?.baseUrl ?? ''; token.value = ''; validation.value = null
}
watch(() => tracker.repoPath, () => {
  token.value = ''
  validation.value = null
  prefixDrafts.value = {}
  savedPrefixDrafts.value = {}
})
function synchronizePrefixDrafts(): void {
  const saved = Object.fromEntries(tracker.connections.map(connection => [connection.connectionId,
    tracker.bindings.find(binding => binding.connectionId === connection.connectionId)?.prefixes.join(', ') ?? '']))
  prefixDrafts.value = Object.fromEntries(tracker.connections.map(connection => {
    const connectionId = connection.connectionId
    const draft = prefixDrafts.value[connectionId]
    const previous = savedPrefixDrafts.value[connectionId]
    return [connectionId, draft !== undefined && previous !== undefined && draft !== previous
      ? draft
      : saved[connectionId] ?? '']
  }))
  savedPrefixDrafts.value = saved
}
watch(() => [tracker.bindings, tracker.connections, tracker.loading], () => {
  if (!tracker.loading) synchronizePrefixDrafts()
}, { immediate: true })
async function connect(): Promise<void> {
  validation.value = null
  const secret = token.value
  token.value = ''
  if (!label.value.trim() || !baseUrl.value.trim() || !secret.trim()) { validation.value = copy.required; return }
  const connection = { connectionId: selectedId.value || crypto.randomUUID(), label: label.value.trim(), baseUrl: baseUrl.value.trim() }
  await tracker.connect(connection, secret)
  if (tracker.recovery?.connection.connectionId === connection.connectionId) edit(tracker.recovery.connection)
}
function prefixes(connectionId: string): void {
  const text = prefixDrafts.value[connectionId]
  if (text === undefined) return
  const keys = text.split(',').map(prefix => prefix.trim())
  if (keys.some(prefix => !prefix) || new Set(keys).size !== keys.length) { validation.value = copy.invalidPrefixes; return }
  validation.value = null
  void tracker.savePrefixes(connectionId, keys)
}
</script>
<template>
  <section class="issue-settings" :aria-label="copy.title" :aria-busy="tracker.loading || tracker.pending">
    <h3>{{ copy.title }}</h3>
    <p v-if="validation" role="alert">{{ validation }}</p>
    <GcMessageRelay v-if="tracker.error" :message="tracker.error" />
    <button v-if="tracker.error" :disabled="tracker.pending" @click="tracker.load">{{ copy.retry }}</button>
    <GcMessageRelay v-if="tracker.notice" severity="info" :message="tracker.notice" />
    <aside v-if="tracker.recovery" role="alert" class="partial">
      <strong>{{ copy.partial }}</strong>
      <p>{{ tracker.recovery.connection.label }} · {{ tracker.recovery.connection.baseUrl }}</p>
      <GcMessageRelay :message="tracker.recovery.metadataError.message" />
      <GcMessageRelay v-if="tracker.recovery.cleanupError" :message="tracker.recovery.cleanupError.message" />
      <button :disabled="tracker.pending" @click="tracker.disconnect(tracker.recovery.connection)">{{ copy.cleanup }}</button>
      <button :disabled="tracker.pending" @click="edit(tracker.recovery.connection)">{{ copy.retry }}</button>
    </aside>
    <form @submit.prevent="connect">
      <select :value="selectedId" :disabled="tracker.pending" :aria-label="copy.title" @change="edit(tracker.connections.find(connection => connection.connectionId === ($event.target as HTMLSelectElement).value))">
        <option value="">{{ copy.add }}</option><option v-for="connection in tracker.connections" :key="connection.connectionId" :value="connection.connectionId">{{ connection.label }}</option>
      </select>
      <label>{{ copy.label }}<input v-model="label" :maxlength="limits.label" :disabled="tracker.pending" autocomplete="off" required /></label>
      <label>{{ copy.url }}<input v-model="baseUrl" type="url" :maxlength="limits.url" :readonly="!!existing || tracker.recovery?.connection.connectionId === selectedId" :disabled="tracker.pending" autocomplete="off" required /></label>
      <label>{{ copy.token }}<input v-model="token" type="password" :disabled="tracker.pending" autocomplete="new-password" required /></label>
      <button type="submit" :disabled="tracker.pending || tracker.loading">{{ existing ? copy.update : copy.save }}</button>
    </form>
    <article v-for="connection in tracker.connections" :key="connection.connectionId">
      <header><strong>{{ connection.label }}</strong><button :disabled="tracker.pending" @click="tracker.disconnect(connection)">{{ copy.disconnect }}</button></header>
      <p>{{ connection.baseUrl }}</p>
      <template v-if="tracker.repoPath">
        <label>{{ copy.prefixes }}<input v-model="prefixDrafts[connection.connectionId]" :disabled="tracker.pending || tracker.loading" :aria-label="`${connection.label} ${copy.prefixes}`" /></label>
        <small>{{ copy.prefixHint }}</small>
        <div class="actions"><button :disabled="tracker.pending || tracker.loading" @click="prefixes(connection.connectionId)">{{ copy.bind }}</button><button :disabled="tracker.pending || tracker.loading" @click="tracker.removePrefixes(connection.connectionId)">{{ copy.unbind }}</button></div>
      </template>
      <p v-else>{{ copy.noRepository }}</p>
    </article>
  </section>
</template>
<style scoped>
.issue-settings { display: grid; gap: 16px; max-width: 620px; }
form, article { display: grid; gap: 10px; padding: 14px; border: 1px solid var(--gc-bd); border-radius: 8px; }
label { display: grid; gap: 5px; font-size: 12px; }
input, select { padding: 7px; color: var(--gc-tx); background: var(--gc-bg); border: 1px solid var(--gc-bd); border-radius: 4px; }
header, .actions { display: flex; justify-content: space-between; gap: 8px; }
button { padding: 6px 10px; border-radius: 4px; background: var(--gc-acbg); color: var(--gc-ac2); }
button:disabled { opacity: .5; } p, small { overflow-wrap: anywhere; color: var(--gc-tx2); }
.partial { padding: 12px; border: 1px solid var(--gc-yellow); border-radius: 6px; }
.loading { min-height: 30px; background: var(--gc-elev); }
</style>
