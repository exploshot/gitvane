import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { nextTick, type ComputedRef, type Ref } from 'vue';
import { useProvidersStore } from '@/stores/providers';
import { useWorkspaceStore } from '@/stores/workspace';
import { isUnavailableRepositoryError } from '@/composables/issueErrors';
import { parseIssueReferences, referenceMatchesRepository } from '@/composables/issueReferences';
import { relativeShort } from '@/composables/useRelativeTime';
import { ISSUE_AVATAR_INITIALS_LENGTH, ISSUE_RELATION_SOURCE_IDS, REPOSITORY_ISSUES_COPY as copy } from '@/constants/repositoryIssues';
import { ISSUE_OPEN_IN_PROVIDER_SHORTCUT, ISSUE_START_WORK_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts';
import type { IssueSource, ProviderIssue, ProviderRepository, TrackerIssuePreview } from '@/types/generated/bindings';
import type { VisibleIssue, IssueDetailState } from '@/composables/useIssueIntake';


interface IssueIntakeRowsContext {
  selectedKey: Ref<string | null>
  menuKey: Ref<string | null>
  listElement: Ref<HTMLElement | null>
  detailState: Ref<IssueDetailState>
  detailRequest: Ref<number>
  branchLinks: Ref<Map<string, string[]>>
  workspace: ReturnType<typeof useWorkspaceStore>
  now: Ref<number>
  displayIssues: ComputedRef<VisibleIssue[]>
  entryId: (entry: VisibleIssue) => string
  entryTitle: (entry: VisibleIssue) => string
  entryTime: (entry: VisibleIssue) => number | null
  open: (issue: ProviderIssue) => Promise<void>
  openTracker: (issue: TrackerIssuePreview) => Promise<void>
  startWork: (id: string, title: string) => Promise<void>
  getRepository: () => ProviderRepository | null
  unavailableRepository: (error?: unknown) => void
}
export function useIssueIntakeRows(context: IssueIntakeRowsContext) {
  const { selectedKey, menuKey, listElement, detailState, detailRequest, branchLinks,
    workspace, now, displayIssues, entryId, entryTitle, entryTime, open, openTracker,
    startWork, unavailableRepository } = context
  function selectEntry(entry: VisibleIssue): void {
    selectedKey.value = entry.key
    menuKey.value = null
    if (entry.kind === 'tracker') return
    const request = ++detailRequest.value
    detailState.value = { kind: 'loading' }
    void (async () => {
      try {
        const target = context.getRepository()
        if (target === null) { detailState.value = { kind: 'unavailable' }; return }
        const result = await useProvidersStore().getIssue(target, entry.issue.number)
        if (request !== detailRequest.value || selectedKey.value !== entry.key) return
        if (result.status === 'error') {
          if (isUnavailableRepositoryError(result.error)) { unavailableRepository(result.error); return }
          detailState.value = { kind: 'unavailable' }
          return
        }
        if (result.data.number !== entry.issue.number
          || result.data.source !== entry.issue.source || result.data.webUrl !== entry.issue.webUrl) {
          detailState.value = { kind: 'unavailable' }
          return
        }
        detailState.value = { kind: 'ready', issue: { ...entry, issue: result.data } }
      } catch (error) {
        if (request === detailRequest.value && selectedKey.value === entry.key) {
          if (isUnavailableRepositoryError(error)) { unavailableRepository(error); return }
          detailState.value = { kind: 'unavailable' }
        }
      }
    })()
  }
  function onRowClick(event: MouseEvent, entry: VisibleIssue): void {
    selectEntry(entry)
    if (event.currentTarget instanceof HTMLElement) event.currentTarget.focus()
  }
  function toggleMenu(entry: VisibleIssue): void {
    const open = menuKey.value !== entry.key
    selectEntry(entry)
    menuKey.value = open ? entry.key : null
  }
  function openEntry(entry: VisibleIssue): void {
    if (entry.kind === 'provider') void open(entry.issue)
    else void openTracker(entry.issue)
    menuKey.value = null
  }
  function startEntry(entry: VisibleIssue): void {
    void startWork(entryId(entry), entryTitle(entry))
    menuKey.value = null
  }
  function entryAssignee(entry: VisibleIssue): string | null {
    return entry.kind === 'provider' ? entry.issue.assignees[0] ?? null
      : entry.issue.assignees[0]?.name ?? entry.issue.assignees[0]?.login ?? null
  }
  function entryInitials(entry: VisibleIssue): string {
    return entryAssignee(entry)?.slice(0, ISSUE_AVATAR_INITIALS_LENGTH).toLocaleUpperCase() ?? ''
  }
  function entryStateLabel(entry: VisibleIssue): string {
    return entry.kind === 'tracker' ? entry.issue.state?.name ?? (entry.issue.resolvedAtMillis === null ? copy.allOpen : copy.closed)
      : entry.issue.state
  }
  function sourceLabel(source: IssueSource): string {
    return source === ISSUE_RELATION_SOURCE_IDS.github ? copy.github : source === ISSUE_RELATION_SOURCE_IDS.gitlab ? copy.gitlab : source === ISSUE_RELATION_SOURCE_IDS.jira ? copy.jira : copy.youtrack
  }
  function linkedBranches(entry: VisibleIssue): string[] {
    const id = entryId(entry)
    const exact = branchLinks.value.get(id) ?? []
    if (entry.kind === 'tracker') return exact
    const target = context.getRepository()
    const qualified = [...branchLinks.value.entries()].filter(([key]) => target !== null && key.endsWith(id)
      && referenceMatchesRepository(key.slice(0, -id.length), target.fullPath))
      .flatMap(([, names]) => names)
    return [...new Set([...exact, ...qualified])]
  }
  function linkedPullRequests(entry: VisibleIssue): { key: string; label: string }[] {
    const target = context.getRepository()
    if (target === null) return []
    return workspace.tabs.filter(tab => tab.kind === 'review' && tab.reviewSource === 'provider' && tab.available
      && tab.review.connectionId === target.connectionId && tab.review.fullPath === target.fullPath
      && parseIssueReferences(tab.label).some(reference => reference.kind === entry.kind
        && reference.issueId === entryId(entry) && referenceMatchesRepository(reference.repository, target.fullPath)))
      .map(tab => ({ key: tab.id, label: tab.label }))
  }
  function updatedLabel(entry: VisibleIssue): string {
    const time = entryTime(entry)
    return time === null ? copy.noUpdated : relativeShort(Math.floor(time / MILLISECONDS_PER_SECOND), now.value)
  }
  function onRowKeydown(event: KeyboardEvent, entry: VisibleIssue, index: number): void {
    if (event.target instanceof HTMLButtonElement && event.key !== 'Escape') return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const offset = event.key === 'ArrowDown' ? 1 : -1
      const next = displayIssues.value[Math.max(0, Math.min(displayIssues.value.length - 1, index + offset))]
      if (next !== undefined) {
        selectEntry(next)
        void nextTick(() => [...(listElement.value?.querySelectorAll<HTMLElement>('[data-issue-key]') ?? [])]
          .find(row => row.dataset.issueKey === next.key)?.focus())
      }
    } else if (event.key === 'Enter') { event.preventDefault(); selectEntry(entry) }
    else if (event.key === 'Escape') { selectedKey.value = null; menuKey.value = null }
    else if (matchesKeyboardShortcut(event, ISSUE_START_WORK_SHORTCUT)) { event.preventDefault(); startEntry(entry) }
    else if (matchesKeyboardShortcut(event, ISSUE_OPEN_IN_PROVIDER_SHORTCUT)) { event.preventDefault(); openEntry(entry) }
  }
  return { selectEntry, onRowClick, toggleMenu, openEntry, startEntry, entryAssignee,
    entryInitials, entryStateLabel, sourceLabel, linkedBranches, linkedPullRequests,
    updatedLabel, onRowKeydown }
}
