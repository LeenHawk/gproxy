import { createStore } from "@/lib/store"
import { API_PREFIX, ORGANIZATION_HEADER, type Api, type ManagementError, type Session } from "./generated"
import { hosted, send } from "./transport"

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
export const session = createStore<Session | null>(null, "gyrcora.session", sessionStorage)
/** Set when a session ended without the user asking for it. */
export const sessionExpired = createStore(false)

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

interface Options {
  body?: unknown
  organization?: string | null
  signal?: AbortSignal
  /** Overrides the session, for the sign-in itself. */
  token?: string
  /** Called with the text of a successful response. */
  inspect?: (body: string) => void
}

/** The untyped request below `call`. Prefer `call`. */
async function request<T>(method: string, path: string, options: Options = {}): Promise<T> {
  const headers: Record<string, string> = { accept: "application/json" }
  const token = options.token ?? session.get()?.token
  if (token && !hosted) headers.authorization = `Bearer ${token}`
  if (options.organization) headers[ORGANIZATION_HEADER] = options.organization
  const body = options.body === undefined ? undefined : JSON.stringify(options.body)
  if (body !== undefined) headers["content-type"] = "application/json"

  let response
  try {
    response = await send({ method, path: API_PREFIX + path, headers, body, signal: options.signal })
  } catch (error) {
    options.signal?.throwIfAborted()
    throw new ApiError("network", 0, error instanceof Error ? error.message : String(error))
  }
  if (response.status >= 200 && response.status < 300) {
    options.inspect?.(response.body)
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

function query(params: object): string {
  const search = new URLSearchParams()
  for (const [name, value] of Object.entries(params)) {
    if (value !== undefined && value !== null && value !== "") search.set(name, String(value))
  }
  const text = search.toString()
  return text && `?${text}`
}

export type Endpoint = keyof Api

/** A field of an endpoint, required only if it has a required member. */
type Field<E, Name extends string> = E extends Record<Name, infer T>
  ? { [key in Name as object extends T ? never : key]: T } & { [key in Name as object extends T ? key : never]?: T }
  : { [key in Name]?: never }

type Input<E> = Field<E, "path"> & Field<E, "query"> & Field<E, "body">
  & { organization?: E extends { organization: true } ? string | null : never }
  & Pick<Options, "signal" | "token" | "inspect">

/** One request of the generated contract, such as `call("GET /keys", { query: { limit: 50 } })`. */
export function call<E extends Endpoint>(
  endpoint: E,
  ...input: object extends Input<Api[E]> ? [input?: Input<Api[E]>] : [input: Input<Api[E]>]
): Promise<Api[E]["response"]>
export function call(endpoint: string, input: object = {}): Promise<unknown> {
  const { path = {}, query: search = {}, ...options } =
    input as Options & { path?: Record<string, string | number>; query?: object }
  const [method, template] = endpoint.split(" ")
  const url = template.replace(/\{(\w+)\}/g, (_, name: string) => encodeURIComponent(path[name]))
  return request(method, url + query(search), options)
}

export async function signIn(username: string, password: string, bootstrap?: string): Promise<void> {
  const result = bootstrap
    ? await call("POST /operator/setup", { token: bootstrap, body: { password } })
    : await call("POST /operator/login", { body: { username, password } })
  session.set(result)
  sessionExpired.set(false)
}

/** Ends the session here even if the gateway cannot be reached. */
export async function signOut(): Promise<void> {
  try {
    await call("POST /operator/logout")
  } finally {
    session.set(null)
    sessionExpired.set(false)
  }
}
