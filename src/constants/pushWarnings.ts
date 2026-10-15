export const PUSH_WARNING_COPY = {
  ignoredHook: (path: string) => `The '${path}' hook was ignored because it's not set as executable.`,
  trackingRefStale: 'Push succeeded, but the local remote-tracking ref is stale. Fetch to refresh it.',
  remoteOidUnknown: 'Push succeeded, but the remote commit after push could not be verified.',
}
