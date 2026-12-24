import { createStore } from "@/lib/store"
import { hosted, send } from "./transport"

export interface Session {
  token: string
  expires_at_ms: number
}

export type ErrorKind =
  | "session" | "disabled" | "forbidden" | "notFound" | "conflict"
  | "invalid" | "unavailable" | "network" | "unexpected"

export class ApiError extends Error {
  constructor(
    readonly kind: ErrorKind,
    readonly status: number,
    readonly reason = "",
    readonly field = "",
  ) {
    super(reason || kind)
  }
}

/** Kept in this tab only. The operator token itself is never stored. */
export const session = createStore<Session | null>(null, "gpmux.session", sessionStorage)
/** Set when a session ended without the user asking for it. */
export const sessionExpired = createStore(false)

const ORGANIZATION_HEADER = "gpmux-organization"

type ManagementError =
  | "Forbidden" | "NotFound" | "Unavailable"
  | { Conflict: { reason: string } }
  | { InvalidField: { field: string; reason: string } }

function failure(status: number, body: string): ApiError {
  let error: ManagementError | null = null
  try {
    error = JSON.parse(body) as ManagementError
  } catch {
    // Rejections before a handler runs are plain text or empty.
  }
  if (error && typeof error === "object") {
    if ("Conflict" in error) return new ApiError("conflict", status, error.Conflict.reason)
    if ("InvalidField" in error) {
      return new ApiError("invalid", status, error.InvalidField.reason, error.InvalidField.field)
    }
  }
  switch (status) {
    case 401: return new ApiError("session", status)
    // The authenticator answers without a body, a permission check with one.
    case 403: return new ApiError(error === "Forbidden" ? "forbidden" : "disabled", status)
    case 404: return new ApiError("notFound", status)
    case 503: return new ApiError("unavailable", status)
    case 400: case 415: case 422: return new ApiError("invalid", status, body)
    default: return new ApiError("unexpected", status, body)
  }
}

export interface Options {
  body?: unknown
  organization?: string | null
  signal?: AbortSignal
  /** Overrides the session, for the sign-in itself. */
  token?: string
}

export async function request<T>(method: string, path: string, options: Options = {}): Promise<T> {
  const headers: Record<string, string> = { accept: "application/json" }
  const token = options.token ?? session.get()?.token
  if (token && !hosted) headers.authorization = `Bearer ${token}`
  if (options.organization) headers[ORGANIZATION_HEADER] = options.organization
  const body = options.body === undefined ? undefined : JSON.stringify(options.body)
  if (body !== undefined) headers["content-type"] = "application/json"

  let response
  try {
    response = await send({ method, path: `/admin/api${path}`, headers, body, signal: options.signal })
  } catch (error) {
    options.signal?.throwIfAborted()
    throw new ApiError("network", 0, error instanceof Error ? error.message : String(error))
  }
  if (response.status >= 200 && response.status < 300) {
    return (response.body ? JSON.parse(response.body) : undefined) as T
  }
  const error = failure(response.status, response.body)
  // A late answer to an older session must not end the current one.
  if (error.kind === "session" && !options.token && token && token === session.get()?.token) {
    session.set(null)
    sessionExpired.set(true)
  }
  throw error
}

type Param = string | number | boolean | null | undefined

export function query(params: Record<string, Param>): string {
  const search = new URLSearchParams()
  for (const [name, value] of Object.entries(params)) {
    if (value !== undefined && value !== null && value !== "") search.set(name, String(value))
  }
  const text = search.toString()
  return text && `?${text}`
}

export async function signIn(token: string): Promise<void> {
  session.set(await request<Session>("POST", "/operator/login", { token }))
  sessionExpired.set(false)
}

/** Ends the session here even if the gateway cannot be reached. */
export async function signOut(): Promise<void> {
  try {
    await request<void>("POST", "/operator/logout")
  } finally {
    session.set(null)
    sessionExpired.set(false)
  }
}
