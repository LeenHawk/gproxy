import type { OperationRoute, OperationRouteRow, Provider } from "@/api/types"
import { spoken } from "@/lib/label"

type Routes = Record<string, OperationRoute | undefined>

const DIALECTS: Record<string, string> = {
  openai: "OpenAI", openai_chat: "OpenAI Chat", openai_responses: "OpenAI Responses", claude: "Claude", gemini: "Gemini",
}
export const dialectName = (dialect: string) => DIALECTS[dialect] ?? spoken(dialect)

/** A key is `{operation}:{dialect}:{transport}`, with `:stream` for the streaming variant over HTTP. */
export function parseKey(key: string) {
  const [operation = "", dialect = "", transport = "", variant] = key.split(":")
  return { operation, dialect, transport, stream: variant === "stream" }
}

/** For places without the texts of this page. */
export function operationName(key: string): string {
  const { operation, dialect, transport, stream } = parseKey(key)
  return [spoken(operation), dialectName(dialect), transport === "websocket" ? "WebSocket" : stream && "streaming"].filter(Boolean).join(" · ")
}

/** The same operation with streaming turned around. */
export const twinKey = (key: string) => (key.endsWith(":stream") ? key.slice(0, -":stream".length) : `${key}:stream`)

/** The same route for the other variant. Null if that variant cannot take it. */
export function twinRoute(route: OperationRoute | undefined, twin: OperationRouteRow): { route: OperationRoute | undefined } | null {
  if (route === "native") return twin.native ? { route } : null
  if (typeof route !== "object") return { route }
  const target = [twinKey(route.convert), route.convert].find((key) => twin.targets.includes(key))
  return target === undefined ? null : { route: { convert: target } }
}

/** Undefined goes back to the default. An empty map stays: without one, the gateway takes over the routes of an older connection. */
export function withRoutes({ operation_routes, ...provider }: Provider, changes: Routes): Provider {
  const routes = Object.fromEntries(Object.entries<OperationRoute | undefined>({ ...operation_routes, ...changes })
    .filter((entry): entry is [string, OperationRoute] => entry[1] !== undefined))
  return { ...provider, operation_routes: routes }
}

/** Addresses belong to the native destination, which can differ from the incoming operation. */
export function destination(row: OperationRouteRow, override: OperationRoute | undefined): string | undefined {
  if (override === undefined && row.default_local) return undefined
  const route = override ?? row.default_route
  if (typeof route === "object") return route.convert
  return route === "native" ? row.key : undefined
}
