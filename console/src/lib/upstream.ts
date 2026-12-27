import type { LimitBlockReason, Reading, Upstream } from "@/api/types"
import type { Tone } from "@/ui/status"

// How to read a limit, as in gyrcora-store/src/supply/state.rs. Whether it stops
// requests depends on the active policy, so the gateway decides that.

const FULL = 1_000_000
const THROTTLE_MS = 30_000

export function resetsAt({ kind, end, received_at_ms }: Reading): number | null {
  if (end && "resets" in end) return end.resets
  return kind === "rate" ? received_at_ms + THROTTLE_MS : null
}

export function isExhausted({ exhausted, level }: Reading): boolean {
  if (exhausted !== null) return exhausted
  if (level === "unknown") return false
  if ("used" in level) return level.used >= FULL
  return ("quota" in level ? level.quota.remaining : level.balance.remaining) <= 0
}

/** Null if the provider reports no share. */
export function usedShare(reading: Reading): number | null {
  if (isExhausted(reading)) return 1
  if (reading.level === "unknown" || "balance" in reading.level) return null
  if ("used" in reading.level) return Math.min(1, reading.level.used / FULL)
  const { remaining, limit } = reading.level.quota
  return limit > 0 ? Math.min(1, Math.max(0, (limit - remaining) / limit)) : null
}

/** The reading says nothing about the present anymore. */
export function isOutdated(reading: Reading, now: number): boolean {
  if (reading.kind === "allowance" && reading.end && "expires" in reading.end) {
    return reading.end.expires <= now && !isExhausted(reading)
  }
  const reset = resetsAt(reading)
  return reset !== null && reset <= now
}

export type Problem =
  | { kind: "invalid"; reason: string }
  | { kind: LimitBlockReason; reading: Reading; until: number | null }
  | { kind: "failing"; operation: string; model: string | null; streak: number }

export function problems(upstream: Upstream, now: number): Problem[] {
  const found: Problem[] = []
  if (upstream.invalid !== null) found.push({ kind: "invalid", reason: upstream.invalid })
  for (const { block, reading } of upstream.limits) {
    if (block && (block.until_ms === null || block.until_ms > now)) {
      found.push({ kind: block.reason, reading, until: block.until_ms })
    }
  }
  for (const { operation, model, streak, retry_at_ms } of upstream.failures) {
    if (retry_at_ms != null && retry_at_ms > now) {
      found.push({ kind: "failing", operation, model, streak })
    }
  }
  return found
}

export function health(upstream: Upstream, now: number): Tone {
  if (!upstream.enabled) return "idle"
  const found = problems(upstream, now)
  if (found.some((problem) => problem.kind === "invalid")) return "fault"
  return found.length ? "caution" : "clear"
}

/** A custom upstream has sockets only if its formats include them. */
export const declaresSocket = (dialects: unknown): boolean =>
  Array.isArray(dialects) && dialects.includes("openai_responses_websocket")
