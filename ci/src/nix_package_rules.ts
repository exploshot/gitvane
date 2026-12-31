export const NIX_PACKAGES = ['gitvane-daemon', 'gitvane-gpui', 'webview-wpe']
export const WPEWEBKIT_PACKAGE = 'wpewebkit'
export const WPEWEBKIT_DEPENDANTS = ['gitvane-gpui', 'webview-wpe']
export const NIX_CACHE_ARCHITECTURE = 'x86_64-linux'
export const NIX_CACHE_INVALID = 'Nix cache needs a plain http or https URL and its public key; set GITVANE_NIX_CACHE_URL and GITVANE_NIX_CACHE_KEY'
export const NIX_CACHE_MISSING = 'set GITVANE_NIX_CACHE_URL and GITVANE_NIX_CACHE_KEY to fetch from a Nix cache'
const NIX_CACHE_URL_PATTERN = /^https?:\/\/[A-Za-z0-9._:[\]/-]+$/
const NIX_CACHE_KEY_PATTERN = /^[A-Za-z0-9._-]+:[A-Za-z0-9+/]+=*$/

export class NixPackageRefusal extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'NixPackageRefusal'
  }
}

export function nixCacheSettings(cache: string): string {
  if (cache === '') return ''
  const [url, key = '', ...rest] = cache.split(' ')
  if (rest.length > 0 || !NIX_CACHE_URL_PATTERN.test(url) || !NIX_CACHE_KEY_PATTERN.test(key)) {
    throw new NixPackageRefusal(NIX_CACHE_INVALID)
  }
  return `\nextra-substituters = ${url}\nextra-trusted-public-keys = ${key}`
}
