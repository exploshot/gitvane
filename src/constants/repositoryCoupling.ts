export const COUPLING_COPY = {
  working: 'Analyzing file coupling',
  unavailable: 'File coupling is unavailable for this repository.',
  selectionLimit: (selected: number, limit: number) =>
    `File coupling is unavailable for ${selected} selected files (limit ${limit}).`,
  unobservedPaths: (count: number) => `Coupling unavailable for ${count} ${count === 1 ? 'file' : 'files'}`,
  reviewWarning: (path: string, companion: string) =>
    `${path} usually changes with ${companion}, which this PR does not touch.`,
  commitWarning: (path: string, companion: string) =>
    `${path} usually changes with ${companion}, which is not staged for this commit.`,
} as const

export const COUPLING_STAGED_IGNORED = new Set(['unmodified', 'ignored', 'untracked', 'conflicted'])
export const COUPLING_RENAMED_FILE_KIND = 'renamed'
