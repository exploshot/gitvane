export const ISSUE_ASSETS = { concurrent: 3, pending: 8, maxBytes: 1024 * 1024, assigneeAvatars: 6, initials: 2, failureKey: 'issue-avatar' } as const
export const ISSUE_ASSET_PNG_SIGNATURE = [137, 80, 78, 71, 13, 10, 26, 10] as const
export const ISSUE_ASSET_SURFACES = { avatar: 'avatar', projectIcon: 'project-icon' } as const
export type IssueAssetSurface = typeof ISSUE_ASSET_SURFACES[keyof typeof ISSUE_ASSET_SURFACES]
const ISSUE_ASSET_SURFACE_LABELS: Record<IssueAssetSurface, string> = { avatar: 'Avatar', 'project-icon': 'Project icon' }
export const ISSUE_ASSET_COPY = {
  retry: 'Retry image loading',
  source: 'Issue tracker',
  unknownHost: 'an unknown host',
  failed: (surface: IssueAssetSurface, subject: string, host: string) =>
    `${ISSUE_ASSET_SURFACE_LABELS[surface]} for ${subject} could not load from ${host}`,
} as const
export const ISSUE_ASSET_LOG_COPY = 'Issue tracker image failed to load'
