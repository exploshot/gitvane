<script setup lang="ts">
import { ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { JIRA_COPY as copy } from '@/constants/jira'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import type { JiraTransition } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string; connectionId: string; issueId: string }>()
const emit = defineEmits<{ updated: [] }>()
const messages = useMessagesStore()
const transitions = ref<JiraTransition[]>([])
const transitionId = ref('')
const commentBody = ref('')
const pullRequestUrl = ref('')
const pullRequestTitle = ref('')
const busy = ref(false)
const failure = ref<string | null>(null)
let selectionVersion = 0
useStoreStatusTask({ kind: 'issues', repoPath: () => props.repoPath,
  subject: () => `${copy.actions}: ${props.issueId}`, active: () => busy.value, failure: () => failure.value,
  publishMessage: false })
watch(() => [props.repoPath, props.connectionId, props.issueId], () => {
  selectionVersion += 1
  busy.value = false; failure.value = null
  transitions.value = []; transitionId.value = ''; commentBody.value = ''
  pullRequestUrl.value = ''; pullRequestTitle.value = ''
})
type IssueAction = 'load' | 'transition' | 'comment' | 'link'
function failureKey(action: IssueAction): string {
  return `jira:${props.repoPath}:${props.connectionId}:${props.issueId}:${action}`
}
function report(action: IssueAction, text: string, detail?: string): void {
  failure.value = text
  messages.add({ key: failureKey(action), severity: 'error',
    source: copy.actions, text, detail })
}
async function loadTransitions(): Promise<void> {
  if (busy.value) return
  const version = selectionVersion
  const repoPath = props.repoPath
  const connectionId = props.connectionId
  const issueId = props.issueId
  failure.value = null; busy.value = true
  try {
    const result = await commands.getJiraTransitions(repoPath, connectionId, issueId)
    if (version !== selectionVersion) return
    if (result.status === 'error') { report('load', copy.transitionFailed, result.error.message); return }
    transitions.value = result.data
    transitionId.value = result.data[0]?.id ?? ''
    messages.dismissKey(failureKey('load'))
  } catch (error) { if (version === selectionVersion) report('load', copy.transitionFailed, String(error)) }
  finally { if (version === selectionVersion) busy.value = false }
}
async function write(action: 'transition' | 'comment' | 'link'): Promise<void> {
  if (busy.value) return
  if (action === 'transition' && !transitionId.value
    || action === 'comment' && !commentBody.value.trim()
    || action === 'link' && (!pullRequestUrl.value.trim() || !pullRequestTitle.value.trim())) {
    report(action, copy.required); return
  }
  const version = selectionVersion
  const repoPath = props.repoPath
  const connectionId = props.connectionId
  const issueId = props.issueId
  const selectedTransitionId = transitionId.value
  const submittedComment = commentBody.value.trim()
  const submittedUrl = pullRequestUrl.value.trim()
  const submittedTitle = pullRequestTitle.value.trim()
  failure.value = null; busy.value = true
  try {
    const result = action === 'transition'
      ? await commands.transitionJiraIssue(repoPath, connectionId, issueId, selectedTransitionId)
      : action === 'comment'
        ? await commands.commentOnJiraIssue(repoPath, connectionId, issueId, submittedComment)
        : await commands.linkJiraPullRequest(repoPath, connectionId, issueId, submittedUrl, submittedTitle)
    if (version !== selectionVersion) return
    if (result.status === 'error') { report(action, copy.writeFailed, result.error.message); return }
    messages.dismissKey(failureKey(action))
    commentBody.value = ''; pullRequestUrl.value = ''; pullRequestTitle.value = ''
    messages.add({ key: `jira:${props.connectionId}:${props.issueId}:updated`, severity: 'info',
      source: copy.actions, text: copy.updated })
    emit('updated')
  } catch (error) { if (version === selectionVersion) report(action, copy.writeFailed, String(error)) }
  finally { if (version === selectionVersion) busy.value = false }
}
</script>

<template>
  <section class="jira-actions" :aria-label="copy.actions">
    <h3>{{ copy.actions }}</h3>
    <GcButton :disabled="busy" @click="loadTransitions">{{ copy.loadTransitions }}</GcButton>
    <div v-if="transitions.length" class="jira-action-row">
      <GcSelect v-model="transitionId" :label="copy.transition" :disabled="busy">
        <option v-for="transition in transitions" :key="transition.id" :value="transition.id">{{ transition.name }}</option>
      </GcSelect>
      <GcButton :disabled="busy || !transitionId" @click="write('transition')">{{ copy.transition }}</GcButton>
    </div>
    <GcFormField :label="copy.commentBody"><GcTextarea v-model="commentBody" :disabled="busy" /></GcFormField>
    <GcButton :disabled="busy || !commentBody.trim()" @click="write('comment')">{{ copy.comment }}</GcButton>
    <GcFormField :label="copy.pullRequestUrl"><GcTextInput v-model="pullRequestUrl" type="url" :disabled="busy" /></GcFormField>
    <GcFormField :label="copy.pullRequestTitle"><GcTextInput v-model="pullRequestTitle" :disabled="busy" /></GcFormField>
    <GcButton :disabled="busy || !pullRequestUrl.trim() || !pullRequestTitle.trim()" @click="write('link')">{{ copy.link }}</GcButton>
  </section>
</template>

<style scoped>
.jira-actions { display: grid; gap: var(--gc-size-8); }
.jira-action-row { display: flex; align-items: end; gap: var(--gc-size-8); }
</style>
