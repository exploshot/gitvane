import type {
  PrQuery,
  SavedPrViewDto,
  SavedPrViewMatchPreview,
  SavedPrViewPage,
  SavedPrViewRejectionDto,
} from '@/types/generated/bindings'

export const SAVED_PR_VIEW_ACCOUNT_ID = 'account-1'
export const SAVED_PR_VIEW_LIST_LIMIT = 256
export const SAVED_PR_VIEW_MATCH_LIMIT = 2000

// see NGG-324: every seeded preset uses a predicate the schema cannot
// evaluate, so a real first listing puts all four in `rejected`.
export const SAVED_PR_VIEW_PRESET_PREDICATES = [
  'assignee',
  'review_requested',
  'ci_status',
  'is_stacked',
] as const

export function rejectedPreset(index: number): SavedPrViewRejectionDto {
  const predicate = SAVED_PR_VIEW_PRESET_PREDICATES[index]
  return {
    id: `preset-${index}`,
    name: `Preset ${index}`,
    sortOrder: index,
    origin: 'preset',
    reason: { kind: 'unsupportedPredicate', predicate },
  }
}

export function customView(overrides: Partial<SavedPrViewDto> = {}): SavedPrViewDto {
  const filter: PrQuery = { state: 'open' }
  return {
    id: 'custom-1',
    providerAccountId: SAVED_PR_VIEW_ACCOUNT_ID,
    name: 'My queue',
    filter,
    sortOrder: 4,
    updatedAt: 1_700_000_000,
    origin: 'custom',
    ...overrides,
  }
}

export function savedPrViewPage(overrides: Partial<SavedPrViewPage> = {}): SavedPrViewPage {
  return {
    views: [customView(), customView({ id: 'custom-2', name: 'Stale', sortOrder: 5 })],
    rejected: SAVED_PR_VIEW_PRESET_PREDICATES.map((_, index) => rejectedPreset(index)),
    limit: SAVED_PR_VIEW_LIST_LIMIT,
    truncated: false,
    ...overrides,
  }
}

export function matchPreview(overrides: Partial<SavedPrViewMatchPreview> = {}): SavedPrViewMatchPreview {
  return { matched: 3, truncated: false, limit: SAVED_PR_VIEW_MATCH_LIMIT, ...overrides }
}

export function ownedIdsOf(page: SavedPrViewPage): string[] {
  return [...page.views.map(view => view.id), ...page.rejected.map(rejection => rejection.id)]
}
