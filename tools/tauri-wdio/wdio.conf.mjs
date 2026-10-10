import { resolve } from 'node:path'

const binary = process.env.GITVANE_E2E_APP_BINARY
if (!binary) throw new Error('GITVANE_E2E_APP_BINARY is required')
const SINGLE_APP_INSTANCE = 1
const ELEMENT_WAIT_MS = 15000
const CONNECTION_WAIT_MS = 90000
const FLOW_TIMEOUT_MS = 120000
const MAIN_WINDOW_LABEL = 'main'

const tauriServiceOptions = {
  appBinaryPath: binary,
  driverProvider: 'embedded',
  captureBackendLogs: true,
}

export const config = {
  runner: 'local',
  specs: [resolve('tests/repository.e2e.mjs'), resolve('tests/preview_webrtc.e2e.mjs'), resolve('tests/preview-permissions.e2e.mjs')],
  maxInstances: SINGLE_APP_INSTANCE,
  capabilities: [{
    browserName: 'tauri',
    'tauri:options': { application: binary },
    'wdio:tauriServiceOptions': { ...tauriServiceOptions, windowLabel: MAIN_WINDOW_LABEL },
  }],
  services: [['@wdio/tauri-service', tauriServiceOptions]],
  framework: 'mocha',
  reporters: ['spec'],
  logLevel: 'warn',
  logLevels: { 'tauri-service': 'info' },
  waitforTimeout: ELEMENT_WAIT_MS,
  connectionRetryTimeout: CONNECTION_WAIT_MS,
  mochaOpts: { ui: 'bdd', timeout: FLOW_TIMEOUT_MS },
}
