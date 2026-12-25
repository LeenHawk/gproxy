import type { Usage, UsageRecord } from "@/api/types"

/** The parts of all tokens. The gateway counts input without cached tokens, so these never overlap. */
export const KINDS = ["input_tokens", "cache_read_tokens", "cache_write_tokens", "output_tokens"] as const
/** Cache writes by lifetime, all part of the cache writes. */
export const LIFETIMES = ["cache_write5m_tokens", "cache_write30m_tokens", "cache_write1h_tokens", "cache_write12h_tokens"] as const
/** Derived here: the sum of the four kinds, and writes whose lifetime the vendor left out. */
export const TOKENS = "tokens"
export const UNTIMED = "cache_write_untimed_tokens"
export const CALLS = "calls"

/** Vendors count cached media here too, so these are part of the prompt and not of one kind. */
export const PROMPT_MEDIA = ["image_input_tokens", "audio_input_tokens", "video_input_tokens"]
export const OUTPUT_DETAILS = ["reasoning_tokens", "image_output_tokens", "audio_output_tokens", "video_output_tokens"]
const TOKEN_METRICS = new Set<string>([CALLS, TOKENS, UNTIMED, ...KINDS, ...LIFETIMES, ...PROMPT_MEDIA, ...OUTPUT_DETAILS])

type Known = number | undefined

/** Undefined only if every value is. */
const add = (values: Known[]): Known =>
  values.reduce<Known>((sum, value) => (value === undefined ? sum : (sum ?? 0) + value), undefined)

/** Undefined means that the vendor did not report it. Zero is a report. */
export function quantity(usage: Pick<Usage, "quantities">, metric: string): Known {
  const { quantities } = usage
  switch (metric) {
    case CALLS: return 1
    case TOKENS: return add(KINDS.map((kind) => quantity(usage, kind)))
    case "cache_write_tokens": return quantities[metric] ?? add(LIFETIMES.map((name) => quantities[name]))
    case UNTIMED: {
      const written = quantity(usage, "cache_write_tokens")
      return written === undefined ? undefined : Math.max(0, written - (add(LIFETIMES.map((name) => quantities[name])) ?? 0))
    }
    default: return quantities[metric]
  }
}

/** Cached share of a prompt, only known if both input and cache reads are. */
export function hits(usage: Pick<Usage, "quantities">): { read: number; prompt: number } | null {
  const input = quantity(usage, "input_tokens")
  const read = quantity(usage, "cache_read_tokens")
  return input === undefined || read === undefined
    ? null : { read, prompt: input + read + (quantity(usage, "cache_write_tokens") ?? 0) }
}

export interface Tally {
  calls: number
  /** Calls whose quantities count. Repeated polls of a video job do not. */
  measured: number
  /** Measured calls with a partial or missing report. */
  incomplete: number
  /** Absent if no call reported the metric. */
  sums: Map<string, { value: number; calls: number }>
  /** Null if no call reported enough to tell. */
  hitRate: number | null
}

export function tally(records: UsageRecord[], repeats: ReadonlySet<string>): Tally {
  const sums: Tally["sums"] = new Map()
  let [measured, incomplete, read, prompt] = [0, 0, 0, 0]
  for (const { id, usage } of records) {
    if (repeats.has(id)) continue
    measured += 1
    if (usage.completeness !== "complete") incomplete += 1
    for (const metric of new Set([TOKENS, ...KINDS, UNTIMED, ...Object.keys(usage.quantities)])) {
      const value = quantity(usage, metric)
      if (value === undefined) continue
      const sum = sums.get(metric) ?? { value: 0, calls: 0 }
      sums.set(metric, { value: sum.value + value, calls: sum.calls + 1 })
    }
    const hit = hits(usage)
    read += hit?.read ?? 0
    prompt += hit?.prompt ?? 0
  }
  sums.set(CALLS, { value: records.length, calls: measured })
  return { calls: records.length, measured, incomplete, sums, hitRate: prompt ? read / prompt : null }
}

/**
 * Every poll of a video job reports the whole job again. Keep the newest
 * report and return the IDs of the others. Records come newest first.
 */
export function repeatedReports(records: UsageRecord[]): Set<string> {
  const kept = new Map<string, UsageRecord>()
  const repeats = new Set<string>()
  const reports = (record: UsageRecord) => Object.keys(record.usage.quantities).length > 0
  for (const record of records) {
    if (!record.usage.video_job_id) continue
    const job = JSON.stringify([record.provider, record.credential_id, record.usage.video_job_id])
    const current = kept.get(job)
    if (current && (reports(current) || !reports(record))) {
      repeats.add(record.id)
      continue
    }
    if (current) repeats.add(current.id)
    kept.set(job, record)
  }
  return repeats
}

/** Metrics outside the token hierarchy, such as searches, images or milliseconds. */
export const otherMetrics = ({ sums }: Tally) => [...sums.keys()].filter((metric) => !TOKEN_METRICS.has(metric)).sort()

/** Lifetimes that were actually written, to add only the columns that say something. */
export const usedLifetimes = ({ sums }: Tally) => [...LIFETIMES, UNTIMED].filter((metric) => sums.get(metric)?.value)
