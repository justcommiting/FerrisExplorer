import { invoke } from '@tauri-apps/api/core'

/** A newer release found on the update endpoint. Snake_case, like the other Rust structs. */
export interface UpdateInfo {
  version: string
  current_version: string
  notes: string | null
  date: string | null
}

export const appApi = {
  checkForUpdate: () => invoke<UpdateInfo | null>('check_for_update'),
  /** Downloads, verifies and installs the update, then restarts the app. */
  installUpdate: (expectedVersion: string) => invoke<void>('install_update', { expectedVersion }),

  /** Records a webview error in the app log. Callers should swallow failures. */
  logFrontendError: (message: string, stack?: string) =>
    invoke<void>('log_frontend_error', { message, stack: stack ?? null }),
  /** Opens the app log folder in the OS file manager. */
  openLogDir: () => invoke<void>('open_log_dir'),
}
