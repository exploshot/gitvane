export const PROGRAMME_COPY = {
  build: (key: string) => `Build ${key}`,
  approve: (key: string) => `Approve ${key}`,
  failure: 'Programme build failed',
} as const
