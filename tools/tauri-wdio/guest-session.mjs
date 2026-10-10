import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { once } from 'node:events'

const GUEST_HTML = `<!doctype html><html><head><title>GitVane preview guest</title></head><body data-ui="preview-guest"><script>
  const send = async (name, probe) => {
    let result
    try { result = await probe() } catch (error) { result = name === 'geolocation' ? error.code : error.name }
    await fetch('/report/' + name, { method: 'POST', body: JSON.stringify(result) })
  }
  const capture = kind => navigator.mediaDevices?.getUserMedia
    ? navigator.mediaDevices.getUserMedia({ [kind]: true }).then(() => 'granted')
    : 'unsupported'
  void send('camera', () => capture('video'))
  void send('microphone', () => capture('audio'))
  void send('geolocation', () => new Promise((resolve, reject) =>
    navigator.geolocation.getCurrentPosition(() => resolve('granted'), reject)))
  void send('notification', () => typeof Notification === 'undefined'
    ? 'unsupported' : Notification.requestPermission())
</script></body></html>`
const LOOPBACK_HOST = '127.0.0.1'
const EPHEMERAL_PORT = 0
const GUEST_PATH = '/'
const REPORTS_PATH = '/reports'
const REPORT_PATH_PREFIX = '/report/'
const PERMISSION_ACCEPTANCE_PATH = '/permission-acceptance'
const HTTP_OK = 200
const HTTP_NO_CONTENT = 204
const HTTP_BAD_REQUEST = 400
const HTTP_NOT_FOUND = 404
const PERMISSION_NAMES = new Set(['camera', 'microphone', 'geolocation', 'notification'])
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
  let permissionAcceptances = 0
  const reports = new Map()
  const server = createServer((request, response) => {
    if (request.url === PERMISSION_ACCEPTANCE_PATH && request.method === 'POST') {
      permissionAcceptances += 1
      response.writeHead(HTTP_NO_CONTENT).end()
      return
    }
    if (request.url === REPORTS_PATH && request.method === 'GET') {
      response.writeHead(HTTP_OK, { 'Content-Type': 'application/json' })
        .end(JSON.stringify(Object.fromEntries(reports)))
      return
    }
    if (request.url?.startsWith(REPORT_PATH_PREFIX) && request.method === 'POST') {
      const name = request.url.slice(REPORT_PATH_PREFIX.length)
      if (!PERMISSION_NAMES.has(name)) {
        response.writeHead(HTTP_BAD_REQUEST).end()
        return
      }
      let body = ''
      request.on('data', chunk => { body += chunk })
      request.on('end', () => {
        try {
          reports.set(name, JSON.parse(body))
          response.writeHead(HTTP_NO_CONTENT).end()
        } catch {
          response.writeHead(HTTP_BAD_REQUEST).end()
        }
      })
      return
    }
    if (request.url !== GUEST_PATH) {
      response.writeHead(HTTP_NOT_FOUND).end()
      return
    }
    requests += 1
    response.writeHead(HTTP_OK, { 'Content-Type': 'text/html; charset=utf-8' }).end(GUEST_HTML)
  })
  server.listen(EPHEMERAL_PORT, LOOPBACK_HOST)
  await once(server, 'listening')
  const address = server.address()
  assert.ok(address && typeof address !== 'string')
  return {
    endpoint: `http://${LOOPBACK_HOST}:${address.port}${GUEST_PATH}`,
    requestCount: () => requests,
    permissionAcceptanceCount: () => permissionAcceptances,
    close: () => new Promise((resolve, reject) => {
      server.close(error => error ? reject(error) : resolve())
    }),
  }
}
