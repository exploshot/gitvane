import {
  FETCH_SHORTCUT, OPEN_SETTINGS_SHORTCUT, OPEN_SHORTCUTS_MODAL_SHORTCUT, PULL_SHORTCUT,
  PUSH_SHORTCUT, SHOW_AGENTS_SHORTCUT, SHOW_HOME_SHORTCUT, SHOW_PULL_REQUESTS_SHORTCUT,
  SHOW_REPOSITORY_SHORTCUT,
} from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut } from '@/constants/keyboardShortcuts'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { REPOSITORY_HEADER_COPY } from '@/constants/repositoryHeader'
import { STASH_COPY } from '@/constants/stash'

const GLOBAL_SEARCH_UNAVAILABILITY_COPY = {
  unavailable: 'Repository unavailable',
  busy: 'Repository command in progress',
  stashSavePending: 'A stash save is in progress',
} as const

export const GLOBAL_SEARCH_COPY = {
  title: 'Search',
  commandTitle: 'Commands',
  commandPlaceholder: 'Search commands…',
  commandHint: 'Type > or press',
  noMatches: 'No matches',
  unavailableRepository: GLOBAL_SEARCH_UNAVAILABILITY_COPY.unavailable,
  unavailability: GLOBAL_SEARCH_UNAVAILABILITY_COPY,
  stashSavePending: GLOBAL_SEARCH_UNAVAILABILITY_COPY.stashSavePending,
  unavailableSettings: 'Settings unavailable',
  commandActions: {
    settings: 'Open Settings',
    shortcuts: 'Show keyboard shortcuts',
    fetch: 'Fetch',
    pull: 'Pull',
    push: 'Push',
    branch: REPOSITORY_HEADER_COPY.newBranch,
    stash: STASH_COPY.stashChanges,
    density: 'Toggle density',
    home: 'Go to Home',
    repository: 'Go to the repository',
    pullRequests: 'Go to Pull requests',
    agents: 'Go to Agents',
    historyPurge: HISTORY_PURGE_COPY.action,
  },
  sections: {
    repositories: 'Repositories',
    refs: 'Branches and tags',
    pullRequests: 'Pull requests',
    actions: 'Actions',
  },
} as const

export type GlobalSearchSectionId = keyof typeof GLOBAL_SEARCH_COPY.sections

export type GlobalSearchCommandId = keyof typeof GLOBAL_SEARCH_COPY.commandActions

export const GLOBAL_SEARCH_COMMANDS: readonly { id: GlobalSearchCommandId; shortcut?: KeyboardShortcut }[] = [
  { id: 'settings', shortcut: OPEN_SETTINGS_SHORTCUT },
  { id: 'shortcuts', shortcut: OPEN_SHORTCUTS_MODAL_SHORTCUT },
  { id: 'fetch', shortcut: FETCH_SHORTCUT },
  { id: 'pull', shortcut: PULL_SHORTCUT },
  { id: 'push', shortcut: PUSH_SHORTCUT },
  { id: 'branch' },
  { id: 'stash' },
  { id: 'density' },
  { id: 'home', shortcut: SHOW_HOME_SHORTCUT },
  { id: 'repository', shortcut: SHOW_REPOSITORY_SHORTCUT },
  { id: 'pullRequests', shortcut: SHOW_PULL_REQUESTS_SHORTCUT },
  { id: 'agents', shortcut: SHOW_AGENTS_SHORTCUT },
  { id: 'historyPurge' },
]

export const GLOBAL_SEARCH_COMMAND_PREFIX = '>'

export const GLOBAL_SEARCH_RESULT_LIMIT = 8
export const GLOBAL_SEARCH_FIRST_INDEX = 0
