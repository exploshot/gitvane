<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { REPOSITORY_COMMAND_COPY as copy } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'

const repository = useRepositoryStore()
const actions = useRepositoryCommands()
const { pending, busy, error, notice, stagedCount, remotes, remotesLoading, deletableBranches } = actions
const active = ref<'commit' | 'branch' | 'fetch' | 'push' | null>(null)
const panel = ref<HTMLElement | null>(null)
const trigger = ref<HTMLButtonElement | null>(null)
const message = ref('')
const name = ref('')
const email = ref('')
const amend = ref(false)
const branchName = ref('')
const startPoint = ref('')
const deleteTarget = ref('')
const deleteConfirmed = ref(false)
const remote = ref('')
const prune = ref(false)
const tags = ref(true)

function close(): void { active.value = null; trigger.value?.focus() }
async function toggle(kind: NonNullable<typeof active.value>, event: MouseEvent): Promise<void> {
  if (active.value === kind) { close(); return }
  trigger.value = event.currentTarget instanceof HTMLButtonElement ? event.currentTarget : null
  active.value = kind
  if (kind === 'branch') startPoint.value = repository.selectedSha ?? repository.currentBranch?.targetSha ?? ''
  if (kind === 'fetch' || kind === 'push') {
    await actions.loadRemotes()
    if (active.value !== kind) return
    remote.value = remotes.value.length === 1 ? remotes.value[0]!.name : ''
  }
  await nextTick()
  panel.value?.querySelector<HTMLElement>('input, textarea, select')?.focus()
}
async function commit(): Promise<void> {
  if (await actions.commit(message.value, name.value, email.value, amend.value)) { message.value = ''; amend.value = false }
}
async function createBranch(): Promise<void> { if (await actions.createBranch(branchName.value, startPoint.value)) branchName.value = '' }
async function deleteBranch(): Promise<void> {
  if (!deleteConfirmed.value) return
  if (await actions.deleteBranch(deleteTarget.value)) { deleteTarget.value = ''; deleteConfirmed.value = false }
}
watch(deleteTarget, () => { deleteConfirmed.value = false })
watch(() => [repository.repoPath, repository.activeTabId], () => {
  active.value = null; message.value = ''; name.value = ''; email.value = ''; amend.value = false
  branchName.value = ''; startPoint.value = ''; deleteTarget.value = ''; deleteConfirmed.value = false; remote.value = ''
})
</script>

<template>
  <div class="repository-commands" @keydown.esc.stop.prevent="close">
    <GcTooltip v-for="kind in ['commit', 'branch', 'fetch', 'push'] as const" :key="kind" v-slot="{ describedBy }" :text="copy[kind]">
      <button type="button" :data-ui="`repo.command.${kind}`" :aria-describedby="describedBy" :aria-expanded="active === kind"
        :disabled="busy" @click="toggle(kind, $event)">{{ copy[kind] }}</button>
    </GcTooltip>
    <span v-if="pending" role="status">{{ copy.working }}</span>
    <span v-else-if="notice && active === null" role="status">{{ notice }}</span>
    <span v-if="error && active === null" role="alert" class="command-error">{{ error }}</span>
    <section v-if="active" ref="panel" class="command-panel" :aria-label="copy[active]">
      <header><b>{{ copy[active] }}</b><button type="button" @click="close">{{ copy.close }}</button></header>
      <p v-if="error" role="alert" class="command-error">{{ error }}</p>
      <p v-if="notice" role="status">{{ notice }}</p>
      <form v-if="active === 'commit'" @submit.prevent="commit">
        <p>{{ stagedCount }} {{ copy.staged }}</p>
        <p v-if="stagedCount === 0">{{ copy.noStaged }}</p>
        <label>{{ copy.message }}<textarea v-model="message" rows="3" required :disabled="pending" /></label>
        <div class="author-fields"><label>{{ copy.authorName }}<input v-model="name" required :disabled="pending"></label><label>{{ copy.authorEmail }}<input v-model="email" type="email" required :disabled="pending"></label></div>
        <p>{{ copy.authorHint }}</p>
        <label class="checkbox"><input v-model="amend" type="checkbox" :disabled="pending || !repository.status?.headSha">{{ copy.amend }}</label>
        <p v-if="amend">{{ copy.amendWarning }}</p>
        <button class="command-submit" type="submit" :disabled="busy || stagedCount === 0 || !message.trim() || !name.trim() || !email.trim()">{{ amend ? copy.amend : copy.commit }}</button>
      </form>
      <template v-else-if="active === 'branch'">
        <form @submit.prevent="createBranch">
          <label>{{ copy.branchName }}<input v-model="branchName" required :disabled="pending"></label>
          <label>{{ copy.startPoint }}<input v-model="startPoint" required :disabled="pending"></label>
          <p>{{ copy.createHint }}</p>
          <button class="command-submit" type="submit" :disabled="busy || !branchName.trim() || !startPoint.trim()">{{ copy.createBranch }}</button>
        </form>
        <form class="delete-branch" @submit.prevent="deleteBranch">
          <label>{{ copy.deleteBranch }}<select v-model="deleteTarget" :disabled="pending"><option value="" disabled>{{ copy.chooseBranch }}</option><option v-for="branch in deletableBranches" :key="branch.fullName" :value="branch.name">{{ branch.name }}</option></select></label>
          <p>{{ copy.deleteWarning }}</p>
          <label class="checkbox"><input v-model="deleteConfirmed" type="checkbox" :disabled="pending || !deleteTarget">{{ copy.confirmDelete }}</label>
          <button class="command-submit" type="submit" :disabled="busy || !deleteTarget || !deleteConfirmed">{{ copy.deleteBranch }}</button>
        </form>
      </template>
      <form v-else @submit.prevent="active === 'fetch' ? actions.fetch(remote, prune, tags) : actions.push(remote)">
        <p v-if="remotesLoading" role="status">{{ copy.loadingRemotes }}</p>
        <label>{{ copy.remote }}<select v-model="remote" required :disabled="pending || remotesLoading"><option value="" disabled>{{ copy.remote }}</option><option v-for="entry in remotes" :key="entry.name" :value="entry.name">{{ entry.name }} · {{ entry.sanitizedUrl }}</option></select></label>
        <p v-if="!remotesLoading && !remotes.length">{{ copy.noRemotes }} <GcButton :disabled="busy" @click="actions.loadRemotes">{{ copy.retry }}</GcButton></p>
        <template v-if="active === 'fetch'">
          <label class="checkbox"><input v-model="prune" type="checkbox" :disabled="pending">{{ copy.prune }}</label>
          <label class="checkbox"><input v-model="tags" type="checkbox" :disabled="pending">{{ copy.tags }}</label>
        </template>
        <template v-else><p>{{ repository.currentBranch?.name ?? copy.detached }}</p><p>{{ copy.pushHint }}</p></template>
        <button class="command-submit" type="submit" :disabled="busy || remotesLoading || !remote || active === 'push' && !repository.currentBranch">{{ copy[active] }}</button>
      </form>
    </section>
  </div>
</template>

<style scoped>
.repository-commands { position: relative; display: flex; align-items: center; gap: var(--gc-size-4); }
.repository-commands > span { color: var(--gc-tx2); font-size: var(--gc-size-11); }
button { padding: var(--gc-size-4) var(--gc-size-8); border-radius: var(--gc-size-4); }
button:hover:not(:disabled) { background: var(--gc-elev); }
button:disabled { opacity: .5; cursor: default; }
button:focus-visible, input:focus-visible, textarea:focus-visible, select:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.command-panel { position: absolute; z-index: 40; top: 100%; left: 50%; transform: translateX(-50%); width: min(480px, calc(100vw - 32px)); max-height: 75vh; overflow: auto; padding: var(--gc-size-12); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-panel); color: var(--gc-tx); box-shadow: 0 8px 24px var(--gc-shadow); }
header { display: flex; align-items: center; justify-content: space-between; }
form { display: flex; flex-direction: column; gap: var(--gc-size-8); margin-top: var(--gc-size-8); }
label { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; }
input, textarea, select { width: 100%; min-width: 0; padding: var(--gc-size-6); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); }
textarea { resize: vertical; }
.author-fields { display: grid; grid-template-columns: minmax(0,1fr) minmax(0,1fr); gap: var(--gc-size-8); }
.checkbox { flex-direction: row; align-items: center; }
.checkbox input { width: auto; }
p { color: var(--gc-tx2); overflow-wrap: anywhere; font-size: var(--gc-size-11); }
.command-error { color: var(--gc-red); }
.command-submit { align-self: flex-end; border: 1px solid var(--gc-bd); background: var(--gc-elev); }
.delete-branch { border-top: 1px solid var(--gc-bd); padding-top: var(--gc-size-12); margin-top: var(--gc-size-12); }
</style>
