<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcIssueFields from '@/components/molecules/GcIssueFields.vue'
import GcIssueIntakeToolbar from '@/components/organisms/GcIssueIntakeToolbar.vue'
import { useIssueIntake } from '@/composables/useIssueIntake'

const props = defineProps<{ repoPath: string | null }>()
const {
  state, issues, trackerBindings, trackerLoading, trackerError, trackerHosts, trackerListReady,
  source, filter, issueState, sort, search, selectedKey, menuKey,
  listElement, now, visibleIssues, entryId, entryTitle, entryState, displayIssues,
  selected, detailLoading, detailUnavailable, loadTrackerDetail, syncTooltip, syncIndicator, hasTrackerPages,
  nextCursor, history, loading, loadError, opening, starting, shell,
  resolve, refresh, next, previous, moreTrackers, selectEntry, onRowClick,
  toggleMenu, openEntry, startEntry, entryAssignee, entryInitials, entryStateLabel, sourceLabel,
  linkedBranches, linkedPullRequests, updatedLabel, onRowKeydown, retryCredentialStore, CREDENTIAL_STORE_COPY, renderSafeMarkdown,
  relativeShort, ISSUE_ROW_HEIGHT_PX, ISSUE_SOURCE_WIDTH_PX, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS, ISSUE_TIME_UNIT_MS, copy,
  useProvidersStore
} = useIssueIntake(props)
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
      <GcIsland class="issue-card">
        <div class="issue-main">
          <GcEmptyState v-if="state.kind === 'credentialStoreUnavailable'" data-ui="issues.credential-store-unavailable" icon="warning" :line="CREDENTIAL_STORE_COPY.unavailable" :detail="CREDENTIAL_STORE_COPY.detail">
            <GcButton @click="retryCredentialStore(async () => { await useProvidersStore().loadAccounts(); await resolve(repoPath) })">{{ CREDENTIAL_STORE_COPY.retry }}</GcButton>
          </GcEmptyState>
          <template v-else-if="state.kind === 'unavailable' || state.kind === 'authorization'"></template>
          <div v-else-if="state.kind === 'notLinked'" class="issue-message">
            <GcButton unstyled v-if="state.reason === 'unconnectedHost' || state.reason === 'unconnectedAccount'" type="button" class="issue-link-button" @click="shell.openSettings('accounts')">{{ copy.connect }}</GcButton>
          </div>
          <p v-if="!loading && loadError === null && issues.length === 0 && nextCursor !== null" role="status" class="issue-notice">{{ copy.continue }}</p>
          <div v-if="displayIssues.length" class="issue-column-headings" aria-hidden="true">
            <span class="issue-id">{{ copy.columnId }}</span><span class="issue-title">{{ copy.columnTitle }}</span><span class="issue-state">{{ copy.columnState }}</span><span class="issue-priority">{{ copy.columnPriority }}</span><span class="issue-assignee-heading">{{ copy.columnAssignee }}</span><span class="issue-source-heading">{{ copy.columnSource }}</span><span class="issue-updated">{{ copy.columnUpdated }}</span><span class="issue-actions">{{ copy.columnActions }}</span>
          </div>
          <ul v-if="displayIssues.length" ref="listElement" class="issue-rows" role="listbox" :aria-label="copy.title">
            <li v-for="(entry, index) in displayIssues" :key="entry.key" :data-source="entry.source" :data-issue-key="entry.key"
              role="option" :aria-selected="selectedKey === entry.key" :tabindex="selectedKey === entry.key || selectedKey === null && index === 0 ? 0 : -1"
              class="issue-row group" :class="selectedKey === entry.key ? 'issue-row-selected' : ''"
              :style="{ height: `${ISSUE_ROW_HEIGHT_PX}px` }" @click="onRowClick($event, entry)" @keydown="onRowKeydown($event, entry, index)"
              @contextmenu.prevent="selectEntry(entry); menuKey = entry.key">
              <span class="issue-id">{{ entryId(entry) }}</span>
              <span class="issue-title" :title="entryTitle(entry)">{{ entryTitle(entry) }}</span>
              <span class="issue-state" :class="`issue-state-${entryState(entry)}`">{{ entryStateLabel(entry) }}</span>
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
                <GcButton unstyled type="button" data-ui="issue.open" :aria-label="copy.open" :title="copy.open" :disabled="opening" @click.stop="openEntry(entry)"><GcIcon name="externalLink" size="utility" /></GcButton>
                <GcButton unstyled type="button" data-ui="issue.start" :aria-label="copy.startWork" :title="copy.startWork" :disabled="starting" @click.stop="startEntry(entry)"><GcIcon name="branch" size="utility" /></GcButton>
                <GcButton unstyled type="button" data-ui="issue.menu" :aria-label="copy.contextActions" :title="copy.contextActions" @click.stop="toggleMenu(entry)"><GcIcon name="moreHorizontal" size="utility" /></GcButton>
              </span>
              <div v-if="menuKey === entry.key" class="issue-menu" role="menu" :aria-label="copy.contextActions">
                <GcButton unstyled role="menuitem" type="button" @click.stop="startEntry(entry)">{{ copy.startWork }}</GcButton>
                <GcButton unstyled role="menuitem" type="button" @click.stop="openEntry(entry)">{{ copy.open }}</GcButton>
              </div>
            </li>
          </ul>
          <div v-else-if="state.kind === 'ready' && source === ISSUE_SOURCE_IDS.youtrack && trackerListReady && !trackerLoading && trackerBindings.length === 0 && trackerError === null" class="issue-message">
            <GcButton unstyled type="button" class="issue-link-button" @click="shell.openSettings('accounts')">{{ copy.connect }}</GcButton>
          </div>
          <GcEmptyState v-else-if="state.kind === 'ready' && !loading && !trackerLoading && loadError === null && trackerError === null && nextCursor === null"
            icon="search" :line="visibleIssues.length || issueState !== ISSUE_STATE_IDS.open ? copy.noResults : copy.empty" />
          <div v-if="state.kind === 'ready' && (issues.length || history.length || nextCursor !== null)" class="pages">
            <GcButton unstyled type="button" :disabled="loading || history.length === 0" @click="previous">{{ copy.previous }}</GcButton>
            <GcButton unstyled type="button" :disabled="loading || nextCursor === null" @click="next">{{ copy.next }}</GcButton>
          </div>
          <GcButton unstyled v-if="hasTrackerPages" type="button" class="issue-more" :disabled="trackerLoading" @click="moreTrackers">{{ copy.loadMore }}</GcButton>
        </div>
        <aside v-if="selected" class="issue-detail" :aria-label="copy.details">
          <header class="issue-detail-header">
            <div class="min-w-0 flex-1"><span class="text-gc-11 text-ac2">{{ entryId(selected) }}</span><h2 class="text-gc-15 font-semibold">{{ entryTitle(selected) }}</h2></div>
            <GcButton unstyled type="button" :aria-label="copy.dismissDetails" @click="selectedKey = null"><GcIcon name="x" size="utility" /></GcButton>
          </header>
          <div v-if="detailUnavailable" class="issue-detail-body">
            <GcButton unstyled type="button" @click="selected.kind === 'tracker' ? loadTrackerDetail() : selectEntry(selected)">{{ copy.retryDetail }}</GcButton>
          </div>
          <div v-else class="issue-detail-body">
            <div class="issue-detail-meta"><span>{{ entryStateLabel(selected) }}</span><span>{{ copy[selected.source] }}{{ selected.kind === 'tracker' ? ` · ${trackerHosts.get(selected.issue.connectionId) ?? selected.issue.connectionId}` : '' }}</span></div>
            <GcIssueFields v-if="!detailLoading" :issue="selected.issue" />
            <section v-if="!detailLoading"><h3>{{ copy.description }}</h3><div v-if="selected.issue.details?.description" data-issue-description v-html="renderSafeMarkdown(selected.issue.details.description)" /><div v-else-if="selected.kind === 'tracker' && selected.issue.descriptionExcerpt" data-issue-description v-html="renderSafeMarkdown(selected.issue.descriptionExcerpt)" /><div v-else-if="selected.kind === 'provider' && selected.issue.description" data-issue-description v-html="renderSafeMarkdown(selected.issue.description)" /><p v-else>{{ copy.noDescription }}</p><p v-if="selected.kind === 'tracker' && !selected.issue.details?.description && selected.issue.descriptionExcerpt">{{ copy.descriptionExcerpt }}</p></section>
            <section v-if="!detailLoading"><h3>{{ copy.comments }}</h3>
              <ul v-if="selected.issue.details?.comments?.length" class="space-y-gc-8"><li v-for="(comment, index) in selected.issue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? copy.unknownAuthor }}</strong> · {{ relativeShort(Math.floor(comment.createdAtMillis / ISSUE_TIME_UNIT_MS), now) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul>
              <p v-else-if="selected.issue.details?.comments || selected.issue.commentCount === 0">{{ copy.noComments }}</p>
            </section>
            <section v-if="!detailLoading"><h3>{{ copy.customFields }}</h3><dl v-if="selected.issue.details?.customFields?.length"><div v-for="field in selected.issue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl><p v-else-if="selected.issue.details?.customFields">{{ copy.noCustomFields }}</p></section>
            <section><h3>{{ copy.branches }}</h3><ul v-if="linkedBranches(selected).length"><li v-for="branch in linkedBranches(selected)" :key="branch" class="issue-branch"><GcIcon name="branch" size="utility" />{{ branch }}</li></ul><p v-else>{{ copy.noBranches }}</p></section>
            <section v-if="!detailLoading"><h3>{{ copy.linkedPullRequests }}</h3><ul v-if="selected.issue.details?.linkedPullRequests?.length || linkedPullRequests(selected).length"><li v-for="link in selected.issue.details?.linkedPullRequests ?? []" :key="`${link.source}:${link.id}`">{{ sourceLabel(link.source) }} · {{ link.id }} · {{ link.title }}</li><li v-for="pullRequest in linkedPullRequests(selected)" :key="pullRequest.key">{{ pullRequest.label }}</li></ul><p v-else-if="selected.issue.details?.linkedPullRequests">{{ copy.noLinkedPullRequests }}</p></section>
            <section v-if="!detailLoading"><h3>{{ copy.linkedIssues }}</h3><ul v-if="selected.issue.details?.linkedIssues?.length"><li v-for="link in selected.issue.details?.linkedIssues ?? []" :key="`${link.source}:${link.id}`">{{ sourceLabel(link.source) }} · {{ link.relationship }} · {{ link.id }} {{ link.title }}</li></ul><p v-else-if="selected.issue.details?.linkedIssues">{{ copy.noLinkedIssues }}</p></section>
            <div class="issue-detail-actions"><GcButton unstyled type="button" :disabled="starting" @click="startEntry(selected)">{{ copy.startWork }}</GcButton><GcButton unstyled type="button" :disabled="opening" @click="openEntry(selected)">{{ copy.open }}</GcButton></div>
          </div>
        </aside>
      </GcIsland>
      <p class="issue-shortcuts">{{ copy.shortcutHint }}</p>
    </div>
  </section>
</template>

<style scoped>
.issue-intake { display: flex; flex-direction: column; min-width: 0; min-height: 0; height: 100%; gap: var(--gc-island-gap); }
.issue-sync-button, .issue-link-button, .pages button, .issue-more, .issue-detail-actions button { display: inline-flex; align-items: center; gap: 5px; border: 1px solid var(--gc-bd); border-radius: 6px; padding: 5px 8px; font-size: 12px; }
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
.issue-state { max-width: 100px; flex: none; overflow: hidden; border-radius: 20px; padding: 2px 8px; color: var(--gc-tx2); background: var(--gc-elev); text-overflow: ellipsis; white-space: nowrap; }
.issue-state-inProgress { color: var(--gc-ac2); background: var(--gc-acbg); }
.issue-state-closed { color: var(--gc-tx3); }
.issue-priority { width: 70px; flex: none; overflow: hidden; color: var(--gc-tx2); text-overflow: ellipsis; white-space: nowrap; }
.issue-avatar-empty { display: inline-flex; width: 22px; height: 22px; flex: none; align-items: center; justify-content: center; border-radius: 50%; color: var(--gc-tx3); background: var(--gc-elev); font-size: 11px; }
.issue-assignee { display: flex; width: var(--gc-size-72); flex: none; align-items: center; }
.issue-avatar-empty { width: auto; height: auto; border-radius: 0; background: transparent; }
.issue-column-headings { display: flex; align-items: center; gap: var(--gc-size-10); padding: var(--gc-size-6) var(--gc-size-14); border-bottom: var(--gc-size-1) solid var(--gc-bd); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.issue-column-headings .issue-state { background: transparent; padding: 0; }
.issue-assignee-heading { width: var(--gc-size-72); flex: none; }
.issue-source-heading { width: var(--issue-source-width); flex: none; }
.issue-column-headings .issue-actions { opacity: 1; }
.issue-source { display: inline-flex; width: var(--issue-source-width); flex: none; align-items: center; gap: var(--gc-size-4); color: var(--gc-ac2); }
.issue-updated { width: 52px; flex: none; color: var(--gc-tx3); text-align: right; white-space: nowrap; }
.issue-actions { display: flex; width: 78px; flex: none; justify-content: flex-end; }
.issue-actions button, .issue-detail-header button { display: inline-flex; width: 26px; height: 26px; align-items: center; justify-content: center; border-radius: 4px; color: var(--gc-tx3); }
.issue-actions button:hover, .issue-detail-header button:hover { color: var(--gc-tx); background: var(--gc-elev); }
.issue-menu { position: absolute; z-index: 10; top: 32px; right: 10px; display: grid; min-width: 150px; border: 1px solid var(--gc-bd); border-radius: 6px; padding: 4px; background: var(--gc-panel); box-shadow: 0 8px 20px #0003; }
.issue-menu button { padding: 6px 8px; border-radius: 4px; text-align: left; }
.issue-menu button:hover { background: var(--gc-elev); }
.issue-detail { width: min(38%, 420px); min-width: 280px; overflow-y: auto; border-left: 1px solid var(--gc-bd); background: var(--gc-panel); }
.issue-detail-header { display: flex; gap: 8px; align-items: flex-start; border-bottom: 1px solid var(--gc-bd); padding: 14px; }
.issue-detail-header h2 { overflow-wrap: anywhere; }
.issue-detail-body { display: grid; gap: 18px; padding: 14px; font-size: 12px; overflow-wrap: anywhere; }
.issue-detail-body h3 { margin-bottom: 6px; color: var(--gc-tx3); font-size: 11px; }
.issue-detail-body p, .issue-detail-body li { color: var(--gc-tx2); }
.issue-detail-meta, .issue-detail-actions { display: flex; flex-wrap: wrap; gap: 8px; color: var(--gc-tx3); }
.issue-branch { display: flex; align-items: center; gap: 6px; }
.pages { display: flex; gap: 8px; padding: 8px 14px; }
.issue-more { margin: 8px 14px; }
.issue-shortcuts { padding: 0 12px; color: var(--gc-tx3); font-size: 11px; }
button:disabled { opacity: .5; }
</style>
