export const GLOBAL_SEARCH_COPY = {
  title: 'Search',
  noMatches: 'No matches',
  sections: {
    repositories: 'Repositories',
    refs: 'Branches and tags',
    pullRequests: 'Pull requests',
  },
} as const

export type GlobalSearchSectionId = keyof typeof GLOBAL_SEARCH_COPY.sections

export const GLOBAL_SEARCH_RESULT_LIMIT = 8
export const GLOBAL_SEARCH_SHORTCUT_KEY = 'k'
export const GLOBAL_SEARCH_FIRST_INDEX = 0
