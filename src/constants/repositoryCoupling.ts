export const COUPLING_COPY = {
  working: 'Analyzing file coupling',
  unavailable: 'File coupling is unavailable for this repository.',
  unobservedPath: (path: string) =>
    `${path} has no recent file history, so coupling is unavailable for this path.`,
  reviewWarning: (path: string, companion: string) =>
    `${path} usually changes with ${companion}, which this PR does not touch.`,
  commitWarning: (path: string, companion: string) =>
    `${path} usually changes with ${companion}, which is not staged for this commit.`,
} as const

export const COUPLING_STAGED_IGNORED = new Set(['unmodified', 'ignored', 'untracked', 'conflicted'])
export const COUPLING_RENAMED_FILE_KIND = 'renamed'
