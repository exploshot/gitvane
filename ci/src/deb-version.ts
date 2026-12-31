const RELEASE_TAG_PATTERN = /^v\d+\.\d+\.\d+(-(beta|rc)\.[1-9]\d*)?$/
const RELEASE_TAG_INVALID = 'release tag must be vX.Y.Z, vX.Y.Z-beta.N or vX.Y.Z-rc.N'
const DEB_EPOCH = 1
const UNTAGGED_UPSTREAM = '0~dev'
const UNTAGGED_FILE_VERSION = 'dev'

export function requireReleaseTag(tag: string): void {
  if (tag !== '' && !RELEASE_TAG_PATTERN.test(tag)) throw new Error(RELEASE_TAG_INVALID)
}

// GitHub renames a release file with a tilde in it, so the file name keeps the tag
export function debVersion(releaseTag: string): { control: string, file: string } {
  requireReleaseTag(releaseTag)
  const release = releaseTag.slice(1)
  return releaseTag === ''
    ? { control: `${DEB_EPOCH}:${UNTAGGED_UPSTREAM}`, file: UNTAGGED_FILE_VERSION }
    : { control: `${DEB_EPOCH}:${release.replace('-', '~')}`, file: release }
}
