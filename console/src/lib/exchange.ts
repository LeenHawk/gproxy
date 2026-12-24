import type { HttpExchange, LogRecord } from "@/api/types"

/** The HTTP part of an exchange. A turn on a socket has none. */
export function http({ exchange }: LogRecord): HttpExchange | null {
  if (exchange.type === "http") return exchange
  return exchange.type === "web_socket" ? exchange.handshake : null
}

export const durationOf = (record: LogRecord): number | null =>
  record.ended_at_ms === null ? null : record.ended_at_ms - record.started_at_ms

/** Until the first content reached this side, null if the body has no stream of outputs. */
export const firstOutput = ({ timing, started_at_ms }: LogRecord): number | null =>
  timing.first_output_at_ms === null ? null : timing.first_output_at_ms - started_at_ms
