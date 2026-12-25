import type { OperationRoute, OperationRouteRow } from "@/api/types"
import { dialectName, parseKey } from "./model"
import { useOperation, useSay } from "./text"

/** Names a route, and its operation or transport only where they differ from the request. */
export function useDescribe() {
  const say = useSay()
  const operation = useOperation()
  return (route: OperationRoute, from: OperationRouteRow): string => {
    if (route === "native") return say("native")
    if (route === "local") return say(from.operation === "count_tokens" ? "counted" : "catalog")
    if (route === "disabled") return say(from.native || from.targets.length ? "disabled" : "unsupported")
    const target = parseKey(route.convert)
    return [
      dialectName(target.dialect),
      target.operation !== from.operation && operation(target.operation),
      target.transport !== from.transport && (target.transport === "websocket" ? "WebSocket" : "HTTP"),
      target.transport === "http" && target.stream !== from.stream && say(target.stream ? "streaming" : "not_streaming"),
    ].filter(Boolean).join(" · ")
  }
}
