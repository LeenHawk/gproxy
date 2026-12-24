import { invoke, isTauri } from "@tauri-apps/api/core"

import type { ConsoleRequest, ConsoleResponse } from "./generated"

type WireRequest = Omit<ConsoleRequest, "headers"> & { headers: Record<string, string>; signal?: AbortSignal }

/** The desktop host adds its own credential, so the window never signs in. */
export const hosted = isTauri()

async function sendHttp({ path, ...init }: WireRequest): Promise<ConsoleResponse> {
  const response = await fetch(path, { ...init, credentials: "omit", cache: "no-store", redirect: "error" })
  return { status: response.status, body: await response.text() }
}

/** `desktop_console_request` in crates/app/src/ipc.rs. */
function sendIpc({ method, path, headers, body }: WireRequest): Promise<ConsoleResponse> {
  const request: ConsoleRequest = { method, path, headers: Object.entries(headers), body }
  return invoke<ConsoleResponse>("desktop_console_request", { request })
}

export const send = hosted ? sendIpc : sendHttp
