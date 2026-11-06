export function trackerConnectionHost(connections: readonly { connectionId: string; baseUrl: string }[],
  connectionId: string): string | undefined {
  const connection = connections.find(candidate => candidate.connectionId === connectionId)
  if (connection === undefined) return undefined
  return URL.canParse(connection.baseUrl) ? new URL(connection.baseUrl).host : undefined
}
