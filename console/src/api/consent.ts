import { ApiError, session, sessionExpired } from "./client"

/** Answers of the authorization server, which are not part of the management API. */
export interface ConsentRequest {
  client_id: string
  client_name: string
  scopes: string[]
  redirect_uri?: string
}

export interface Decision {
  decision: "approve" | "deny"
  organization_id: string | null
}

async function request<T>(path: string, body?: object): Promise<T> {
  const token = session.get()?.token
  const headers: Record<string, string> = { accept: "application/json" }
  if (token) headers.authorization = `Bearer ${token}`
  if (body) headers["content-type"] = "application/json"
  let response
  try {
    response = await fetch(`/v1/oauth/${path}`, {
      method: body ? "POST" : "GET", headers, body: body && JSON.stringify(body), credentials: "omit", cache: "no-store",
    })
  } catch (error) {
    throw new ApiError("network", 0, String(error))
  }
  const answer = await response.json().catch(() => null) as (T & { error_description?: string; error?: string }) | null
  if (response.ok && answer) return answer
  if (response.status === 401) {
    session.set(null)
    sessionExpired.set(true)
    throw new ApiError("session", 401)
  }
  if (response.status === 403 && !answer) throw new ApiError("forbidden", 403)
  if (response.status === 404 && !answer) throw new ApiError("notFound", 404)
  if (response.status === 503) throw new ApiError("unavailable", 503)
  throw new ApiError("invalid", response.status, answer?.error_description ?? answer?.error ?? String(response.status))
}

export const readAuthorization = (query: string) => request<ConsentRequest | { redirect_to: string }>(`authorize?${query}`)
export const decideAuthorization = (query: string, decision: Decision) =>
  request<{ redirect_to: string }>("authorize", { query, ...decision })
export const readDevice = (code: string) => request<ConsentRequest>(`device?user_code=${encodeURIComponent(code)}`)
export const decideDevice = (code: string, decision: Decision) =>
  request<{ approved: boolean }>("device", { user_code: code, ...decision })
