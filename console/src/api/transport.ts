import { invoke, isTauri } from "@tauri-apps/api/core"

export interface WireRequest {
  method: string
  path: string
  headers: Record<string, string>
  body?: string
  signal?: AbortSignal
}

export interface WireResponse {
  status: number
  body: string
}

/** The desktop host adds its own credential, so the window never signs in. */
export const hosted = isTauri()

async function sendHttp({ path, ...init }: WireRequest): Promise<WireResponse> {
  const response = await fetch(path, { ...init, credentials: "omit", cache: "no-store", redirect: "error" })
  return { status: response.status, body: await response.text() }
}

/** `desktop_console_request` in crates/app/src/ipc.rs. */
function sendIpc({ method, path, headers, body }: WireRequest): Promise<WireResponse> {
  return invoke<WireResponse>("desktop_console_request", {
    request: { method, path, headers: Object.entries(headers), body },
  })
}

export const send = hosted ? sendIpc : sendHttp
