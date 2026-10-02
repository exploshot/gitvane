interface ImportMetaEnv {
  readonly TAURI_ENV_PLATFORM?: string
}

interface NavigatorUAData {
  readonly platform: string
}

interface Navigator {
  readonly userAgentData?: NavigatorUAData
}
