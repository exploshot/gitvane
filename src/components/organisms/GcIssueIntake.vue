<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCredentialWaitingState from '@/components/molecules/GcCredentialWaitingState.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcIssueFields from '@/components/molecules/GcIssueFields.vue'
import GcJiraIssueActions from '@/components/organisms/GcJiraIssueActions.vue'
import GcIssueIntakeToolbar from '@/components/organisms/GcIssueIntakeToolbar.vue'
import { useIssueIntake } from '@/composables/useIssueIntake'
import { useMessagesStore } from '@/stores/messages'
import { ref, watch } from 'vue'

const menuAnchor = ref<HTMLElement | null>(null)

const props = defineProps<{ repoPath: string | null }>()
const messages = useMessagesStore()
const {
  state, issues, trackerBindings, trackerLoading, trackerError, trackerHosts, trackerSources, trackerListReady,
  source, filter, issueState, sort, search, selectedKey, menuKey,
  listElement, now, visibleIssues, entryId, entryTitle, entryState, displayIssues,
  selected, detailLoading, detailUnavailable, loadTrackerDetail, refreshTrackerList, syncTooltip, syncIndicator, hasTrackerPages,
  nextCursor, history, loading, loadError, opening, starting, shell,
  resolve, refresh, next, previous, moreTrackers, prepareJiraFlow, selectEntry, onRowClick,
  toggleMenu, openEntry, startEntry, entryAssignee, entryInitials, entryStateLabel, sourceLabel,
  linkedBranches, linkedPullRequests, updatedLabel, onRowKeydown, retryCredentialStore, renderSafeMarkdown,
  relativeShort, ISSUE_ROW_HEIGHT_PX, ISSUE_SOURCE_WIDTH_PX, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, copy,
  useProvidersStore
} = useIssueIntake(props)
watch(state, current => {
  if (current.kind !== 'unavailable' && current.kind !== 'authorization') return
  if (messages.items.some(item => item.text === current.message)) return
  messages.add({ key: `repository-issues:state:${props.repoPath ?? ''}`, severity: props.repoPath === null ? 'warning' : 'error', source: copy.title, text: current.message })
}, { immediate: true })
function onJiraUpdated(): void {
  void loadTrackerDetail()
  refreshTrackerList()
}
</script>

<template>
  <section class="issue-intake" :aria-label="copy.title" :data-issues-state="state.kind" :style="{ '--issue-source-width': `${ISSUE_SOURCE_WIDTH_PX}px` }">
    <GcIssueIntakeToolbar
      :repo-path="repoPath" v-model:search="search" v-model:source="source"
      v-model:filter="filter" v-model:sort="sort" v-model:issue-state="issueState"
      :sync-tooltip="syncTooltip" :sync-indicator="syncIndicator"
      :loading="loading" :tracker-loading="trackerLoading" @refresh="refresh()"
    />
    <div class="issue-content">
      <GcSurface variant="island" class="issue-card">
        <div class="issue-main">
          <GcCredentialWaitingState v-if="state.kind === 'credentialStoreUnavailable'" data-ui="issues.credential-store-unavailable" show-account-settings
            @retry="retryCredentialStore(async () => { await useProvidersStore().loadAccounts(); await resolve(repoPath) })"
            @open-settings="shell.openSettings('accounts')" />
          <template v-else-if="state.kind === 'unavailable' || state.kind === 'authorization'"></template>
          <div v-else-if="state.kind === 'notLinked'" class="issue-message">
            <GcButton size="sm" v-if="state.reason === 'unconnectedHost' || state.reason === 'unconnectedAccount'" type="button" @click="shell.openSettings('accounts')">{{ copy.connect }}</GcButton>
          </div>
          <p v-if="!loading && loadError === null && issues.length === 0 && nextCursor !== null" role="status" class="issue-notice">{{ copy.continue }}</p>
          <div v-if="displayIssues.length" class="issue-column-headings" aria-hidden="true">
            <span class="issue-id">{{ copy.columnId }}</span><span class="issue-title">{{ copy.columnTitle }}</span><span>{{ copy.columnState }}</span><span class="issue-priority">{{ copy.columnPriority }}</span><span class="issue-assignee-heading">{{ copy.columnAssignee }}</span><span class="issue-source-heading">{{ copy.columnSource }}</span><span class="issue-updated">{{ copy.columnUpdated }}</span><span class="issue-actions">{{ copy.columnActions }}</span>
          </div>
          <ul v-if="displayIssues.length" ref="listElement" class="issue-rows" role="listbox" :aria-label="copy.title">
            <li v-for="(entry, index) in displayIssues" :key="entry.key" :data-source="entry.source" :data-issue-key="entry.key"
              role="option" :aria-selected="selectedKey === entry.key" :tabindex="selectedKey === entry.key || selectedKey === null && index === 0 ? 0 : -1"
              class="issue-row group" :class="selectedKey === entry.key ? 'issue-row-selected' : ''"
              :style="{ height: `${ISSUE_ROW_HEIGHT_PX}px` }" @click="onRowClick($event, entry)" @keydown="onRowKeydown($event, entry, index)"
              @contextmenu.prevent="menuAnchor = $event.currentTarget as HTMLElement; selectEntry(entry); menuKey = entry.key">
              <span class="issue-id">{{ entryId(entry) }}</span>
              <span class="issue-title" :title="entryTitle(entry)">{{ entryTitle(entry) }}</span>
              <GcStatusPill :tone="entryState(entry) === 'inProgress' ? 'accent' : 'neutral'" :label="entryStateLabel(entry)" class="max-w-gc-100" />
              <span class="issue-priority" :title="entry.kind === 'tracker' ? entry.issue.priority?.name ?? copy.noPriority : copy.noPriority">{{ entry.kind === 'tracker' ? entry.issue.priority?.name ?? copy.noPriority : copy.noPriority }}</span>
              <span class="issue-assignee">
                <GcUserAvatar v-if="entryAssignee(entry) !== null" :initials="entryInitials(entry)" :label="entryAssignee(entry) ?? copy.noAssignee" size="row" />
                <span v-else class="issue-avatar-empty" :title="copy.noAssignee">{{ copy.noAssignee }}</span>
              </span>
              <span class="issue-source" :title="copy[entry.source]" :aria-label="copy[entry.source]">
                <GcIcon :name="entry.source === ISSUE_SOURCE_IDS.github ? 'repository' : 'remote'" size="utility" />
                <span>{{ copy[entry.source] }}</span>
              </span>
              <span class="issue-updated">{{ updatedLabel(entry) }}</span>
              <span class="issue-actions">
                <GcButton size="iconAction" variant="mutedIcon" type="button" data-ui="issue.open" :aria-label="copy.open" :title="copy.open" :disabled="opening" @click.stop="openEntry(entry)"><GcIcon name="externalLink" size="utility" /></GcButton>
                <GcButton size="iconAction" variant="mutedIcon" type="button" data-ui="issue.start" :aria-label="copy.startWork" :title="copy.startWork" :disabled="starting" @click.stop="startEntry(entry)"><GcIcon name="branch" size="utility" /></GcButton>
                <GcButton size="iconAction" variant="mutedIcon" type="button" data-ui="issue.menu" :aria-label="copy.contextActions" :title="copy.contextActions" :aria-expanded="menuKey === entry.key" aria-haspopup="menu" @click.stop="menuAnchor = $event.currentTarget as HTMLElement; toggleMenu(entry)"><GcIcon name="moreHorizontal" size="utility" /></GcButton>
              </span>
              <GcPopover v-if="menuKey === entry.key" inline :anchor="menuAnchor" :label="copy.contextActions" role="menu" placement="belowEnd" focus-on-open class="issue-menu" @close="menuKey = null">
                <GcMenuItem @click.stop="startEntry(entry)">{{ copy.startWork }}</GcMenuItem>
                <GcMenuItem @click.stop="openEntry(entry)">{{ copy.open }}</GcMenuItem>
              </GcPopover>
            </li>
          </ul>
          <div v-else-if="state.kind === 'ready' && (source === ISSUE_SOURCE_IDS.youtrack || source === ISSUE_SOURCE_IDS.jira) && trackerListReady && !trackerLoading && !trackerBindings.some(binding => trackerSources.get(binding.connectionId) === source) && trackerError === null" class="issue-message">
            <GcButton size="sm" type="button" @click="shell.openSettings('accounts')">{{ copy.connect }}</GcButton>
          </div>
          <GcEmptyState v-else-if="state.kind === 'ready' && !loading && !trackerLoading && loadError === null && trackerError === null && nextCursor === null"
            icon="search" :line="visibleIssues.length || issueState !== ISSUE_STATE_IDS.open ? copy.noResults : copy.empty" />
          <div v-if="state.kind === 'ready' && (issues.length || history.length || nextCursor !== null)" class="pages">
            <GcButton size="sm" type="button" :disabled="loading || history.length === 0" @click="previous">{{ copy.previous }}</GcButton>
            <GcButton size="sm" type="button" :disabled="loading || nextCursor === null" @click="next">{{ copy.next }}</GcButton>
          </div>
          <GcButton size="sm" v-if="hasTrackerPages" type="button" class="mx-gc-14 my-gc-8" :disabled="trackerLoading" @click="moreTrackers">{{ copy.loadMore }}</GcButton>
        </div>
        <aside v-if="selected" class="issue-detail" :aria-label="copy.details">
          <header class="issue-detail-header">
            <div class="min-w-0 flex-1"><span class="text-gc-11 text-ac2">{{ entryId(selected) }}</span><h2 class="text-gc-15 font-semibold">{{ entryTitle(selected) }}</h2></div>
            <GcButton size="iconAction" variant="mutedIcon" type="button" :aria-label="copy.dismissDetails" @click="selectedKey = null"><GcIcon name="x" size="utility" /></GcButton>
          </header>
          <div v-if="detailUnavailable" class="issue-detail-body">
            <GcButton size="sm" type="button" @click="selected.kind === 'tracker' ? loadTrackerDetail() : selectEntry(selected)">{{ copy.retryDetail }}</GcButton>
          </div>
          <div v-else class="issue-detail-body">
            <div class="issue-detail-meta"><span>{{ entryStateLabel(selected) }}</span><span>{{ copy[selected.source] }}{{ selected.kind === 'tracker' ? ` · ${trackerHosts.get(selected.issue.connectionId) ?? selected.issue.connectionId}` : '' }}</span></div>
            <GcIssueFields v-if="!detailLoading" :issue="selected.issue" />
            <section v-if="!detailLoading"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.description" class="mb-gc-6" /><div v-if="selected.issue.details?.description" data-issue-description v-html="renderSafeMarkdown(selected.issue.details.description)" /><div v-else-if="selected.kind === 'tracker' && selected.issue.descriptionExcerpt" data-issue-description v-html="renderSafeMarkdown(selected.issue.descriptionExcerpt)" /><div v-else-if="selected.kind === 'provider' && selected.issue.description" data-issue-description v-html="renderSafeMarkdown(selected.issue.description)" /><GcEmptyState v-else icon="file" :line="copy.noDescription" /><p v-if="selected.kind === 'tracker' && !selected.issue.details?.description && selected.issue.descriptionExcerpt">{{ copy.descriptionExcerpt }}</p></section>
            <section v-if="!detailLoading"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.comments" class="mb-gc-6" />
              <ul v-if="selected.issue.details?.comments?.length" class="space-y-gc-8"><li v-for="(comment, index) in selected.issue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? copy.unknownAuthor }}</strong> · {{ relativeShort(Math.floor(comment.createdAtMillis / MILLISECONDS_PER_SECOND), now) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul>
              <GcEmptyState v-else-if="selected.issue.details?.comments || selected.issue.commentCount === 0" icon="messageSquare" :line="copy.noComments" />
            </section>
            <section v-if="!detailLoading"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.customFields" class="mb-gc-6" /><dl v-if="selected.issue.details?.customFields?.length"><div v-for="field in selected.issue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl><GcEmptyState v-else-if="selected.issue.details?.customFields" icon="file" :line="copy.noCustomFields" /></section>
            <section><GcSectionHeader variant="eyebrow" as="h3" :title="copy.branches" class="mb-gc-6" /><ul v-if="linkedBranches(selected).length"><li v-for="branch in linkedBranches(selected)" :key="branch" class="issue-branch"><GcIcon name="branch" size="utility" />{{ branch }}</li></ul><GcEmptyState v-else icon="branch" :line="copy.noBranches" /></section>
            <section v-if="!detailLoading"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.linkedPullRequests" class="mb-gc-6" /><ul v-if="selected.issue.details?.linkedPullRequests?.length || linkedPullRequests(selected).length"><li v-for="link in selected.issue.details?.linkedPullRequests ?? []" :key="`${link.source}:${link.id}`">{{ sourceLabel(link.source) }} · {{ link.id }} · {{ link.title }}</li><li v-for="pullRequest in linkedPullRequests(selected)" :key="pullRequest.key">{{ pullRequest.label }}</li></ul><GcEmptyState v-else-if="selected.issue.details?.linkedPullRequests" icon="pullRequests" :line="copy.noLinkedPullRequests" /></section>
            <section v-if="!detailLoading"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.linkedIssues" class="mb-gc-6" /><ul v-if="selected.issue.details?.linkedIssues?.length"><li v-for="link in selected.issue.details?.linkedIssues ?? []" :key="`${link.source}:${link.id}`">{{ sourceLabel(link.source) }} · {{ link.relationship }} · {{ link.id }} {{ link.title }}</li></ul><GcEmptyState v-else-if="selected.issue.details?.linkedIssues" icon="file" :line="copy.noLinkedIssues" /></section>
            <div class="issue-detail-actions"><GcButton size="sm" type="button" :disabled="starting" @click="startEntry(selected)">{{ copy.startWork }}</GcButton><GcButton size="sm" type="button" :disabled="opening" @click="openEntry(selected)">{{ copy.open }}</GcButton></div>
            <GcButton v-if="selected.kind === 'tracker' && selected.source === ISSUE_SOURCE_IDS.jira" size="sm" type="button" @click="prepareJiraFlow(selected.issue)">{{ copy.prepareFlow }}</GcButton>
            <GcJiraIssueActions v-if="selected.kind === 'tracker' && selected.source === ISSUE_SOURCE_IDS.jira && repoPath !== null"
              :repo-path="repoPath" :connection-id="selected.issue.connectionId" :issue-id="selected.issue.issueId"
              @updated="onJiraUpdated" />
          </div>
        </aside>
      </GcSurface>
      <p class="issue-shortcuts">{{ copy.shortcutHint }}</p>
    </div>
  </section>
</template>

<style scoped>
.issue-intake { display: flex; flex-direction: column; min-width: 0; min-height: 0; height: 100%; gap: var(--gc-island-gap); }
.issue-content { display: flex; flex: 1; min-height: 0; min-width: 0; flex-direction: column; gap: var(--gc-island-gap); overflow: hidden; }
.issue-card { display: flex; flex: 1; min-width: 0; min-height: 0; overflow: hidden; }
.issue-main { flex: 1; min-width: 0; overflow-y: auto; }
.issue-message { display: flex; align-items: center; }
.issue-notice { padding: 8px 14px; color: var(--gc-tx3); font-size: 12px; }
.issue-rows { list-style: none; margin: 0; padding: 0; }
.issue-row { display: flex; position: relative; align-items: center; gap: 10px; min-width: 0; border-bottom: 1px solid var(--gc-bd); padding: 0 14px; cursor: pointer; font-size: 12px; }
.issue-row:hover { background: var(--gc-elev); }
.issue-row-selected { background: var(--gc-acbg); }
.issue-row:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
.issue-id { width: 72px; flex: none; overflow: hidden; color: var(--gc-tx3); font-family: monospace; text-overflow: ellipsis; white-space: nowrap; }
.issue-title { min-width: 0; flex: 1; overflow: hidden; font-weight: 600; text-overflow: ellipsis; white-space: nowrap; }
.issue-priority { width: 70px; flex: none; overflow: hidden; color: var(--gc-tx2); text-overflow: ellipsis; white-space: nowrap; }
.issue-avatar-empty { display: inline-flex; width: 22px; height: 22px; flex: none; align-items: center; justify-content: center; border-radius: 50%; color: var(--gc-tx3); background: var(--gc-elev); font-size: 11px; }
.issue-assignee { display: flex; width: var(--gc-size-72); flex: none; align-items: center; }
.issue-avatar-empty { width: auto; height: auto; border-radius: 0; background: transparent; }
.issue-column-headings { display: flex; align-items: center; gap: var(--gc-size-10); padding: var(--gc-size-6) var(--gc-size-14); border-bottom: var(--gc-size-1) solid var(--gc-bd); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.issue-assignee-heading { width: var(--gc-size-72); flex: none; }
.issue-source-heading { width: var(--issue-source-width); flex: none; }
.issue-column-headings .issue-actions { opacity: 1; }
.issue-source { display: inline-flex; width: var(--issue-source-width); flex: none; align-items: center; gap: var(--gc-size-4); color: var(--gc-ac2); }
.issue-updated { width: 52px; flex: none; color: var(--gc-tx3); text-align: right; white-space: nowrap; }
.issue-actions { display: flex; width: 78px; flex: none; justify-content: flex-end; }
.issue-menu { display: grid; min-width: var(--gc-size-150); padding: var(--gc-size-4); }
.issue-detail { width: min(38%, 420px); min-width: 280px; overflow-y: auto; border-left: 1px solid var(--gc-bd); background: var(--gc-panel); }
.issue-detail-header { display: flex; gap: 8px; align-items: flex-start; border-bottom: 1px solid var(--gc-bd); padding: 14px; }
.issue-detail-header h2 { overflow-wrap: anywhere; }
.issue-detail-body { display: grid; gap: 18px; padding: 14px; font-size: 12px; overflow-wrap: anywhere; }
.issue-detail-body p, .issue-detail-body li { color: var(--gc-tx2); }
.issue-detail-meta, .issue-detail-actions { display: flex; flex-wrap: wrap; gap: 8px; color: var(--gc-tx3); }
.issue-branch { display: flex; align-items: center; gap: 6px; }
.pages { display: flex; gap: 8px; padding: 8px 14px; }
.issue-shortcuts { padding: 0 12px; color: var(--gc-tx3); font-size: 11px; }
button:disabled { opacity: .5; }
</style>
