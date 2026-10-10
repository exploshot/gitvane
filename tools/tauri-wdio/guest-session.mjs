import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { once } from 'node:events'

const GUEST_HTML = '<!doctype html><html><head><title>GitVane preview guest</title></head><body data-ui="preview-guest"></body></html>'
const LOOPBACK_HOST = '127.0.0.1'
const EPHEMERAL_PORT = 0
const GUEST_PATH = '/'
const GUEST_REVISION = 'a'.repeat(40)
const SESSION_GENERATION = 1

export const PREVIEW_SESSION_ID = JSON.stringify({
  identity: {
    repositoryIdentity: 'directory:wdio:preview',
    providerRepositoryId: 'provider:wdio',
    pullRequestId: 'pull:wdio',
    revision: GUEST_REVISION,
  },
  generation: SESSION_GENERATION,
})

export async function startGuestSession() {
  let requests = 0
  const server = createServer((request, response) => {
    if (request.url !== GUEST_PATH) {
      response.writeHead(404).end()
      return
    }
    requests += 1
    response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(GUEST_HTML)
  })
  server.listen(EPHEMERAL_PORT, LOOPBACK_HOST)
  await once(server, 'listening')
  const address = server.address()
  assert.ok(address && typeof address !== 'string')
  return {
    endpoint: `http://${LOOPBACK_HOST}:${address.port}${GUEST_PATH}`,
    requestCount: () => requests,
    close: () => new Promise((resolve, reject) => {
      server.close(error => error ? reject(error) : resolve())
    }),
  }
}
