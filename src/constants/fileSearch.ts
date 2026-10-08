import { pluralize } from '@/utils/pluralize'

export const FILE_SEARCH_COPY = {
  placeholder: 'Filter files by name or path…',
  label: 'Fuzzy file search',
  hint: 'Match filenames or paths, including abbreviations. Separate terms with spaces. Escape clears the filter.',
  clear: 'Clear file filter',
  empty: 'No files match this filter.',
  count: (visible: number, total: number) => `${visible} of ${pluralize(total, 'file')}`,
} as const
