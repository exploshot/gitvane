export const USER_LAYER_COPY = {
  group: 'User guest layers',
  unsupported: 'Self-built or modified images are unsupported and unverified.',
  name: 'Layer name',
  packages: 'Nixpkgs attributes',
  packagesHint: 'Separate attribute names with spaces.',
  flake: 'Flake reference',
  flakeHint: 'Use a nixpkgs flake attribute such as nixpkgs#ripgrep. The base revision is pinned automatically.',
  source: 'Package source',
  packagesSource: 'Packages',
  flakeSource: 'Flake',
  build: 'Build layer',
  refresh: 'Refresh layers',
  activate: 'Activate',
  remove: 'Remove',
  active: 'Active',
  installed: 'Installed',
  corrupt: 'Unavailable',
  incompatible: 'Incompatible with current base image',
  revision: 'Built against nixpkgs',
  empty: 'No user layers built.',
  unavailable: 'User layers unavailable',
  unverified: 'Unverified',
  digest: 'Local digest',
  bytes: 'Bytes',
  invalid: 'Enter a valid layer name and exactly one package source.',
  buildSubject: (name: string) => `Building user layer ${name}`,
  stages: {
    fetching: 'Fetching builder image',
    starting: 'Starting build VM',
    building: 'Building guest layer',
    installing: 'Installing guest layer',
    activating: 'Activating guest layer',
  },
  activateSubject: (name: string) => `Activating user layer ${name}`,
  removeSubject: (name: string) => `Removing user layer ${name}`,
} as const

export const USER_LAYER_NAME_PATTERN = /^[a-z][a-z0-9-]*$/
export const USER_LAYER_PACKAGE_SEPARATOR = /\s+/
export const USER_LAYER_MAX_NAME_BYTES = 64
export const USER_LAYER_INVALID_MESSAGE_KEY = 'user-layer-invalid'
