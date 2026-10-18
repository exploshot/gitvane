export const RELEASE_COPY = {
  title: 'Release notes',
  open: 'View release notes',
  from: 'From tag',
  to: 'To tag',
  load: 'Build release notes',
  copy: 'Copy Markdown',
  export: 'Export Markdown',
  unavailable: 'Release notes are unavailable for this repository or tag pair.',
  noTags: 'Two tags are needed to build release notes.',
  selectDifferent: 'Choose two different tags.',
  empty: 'There are no commits between these tags.',
  breaking: 'Breaking changes',
  groupTitle: (kind: string, scope: string | null | undefined) => scope === null || scope === undefined ? kind : `${kind} (${scope})`,
  copyUnavailable: 'Clipboard access is unavailable.',
  exportUnavailable: 'Export is unavailable.',
  progress: 'Building release notes',
} as const

export const RELEASE_EXPORT_FILENAME = 'gitvane-changelog.md'
export const RELEASE_EXPORT_MIME = 'text/markdown'
export const RELEASE_MESSAGE_IDENTITY = 'release'
