import type { Order } from "@/api/types"

/** What a condition of a scheduling rule can be about, and where it finds one object or a group of them. */
const FIELDS = {
  user: ["caller.user", "caller.groups."],
  organization: ["caller.organization"],
  model: ["request.model", "model.groups."],
  operation: ["request.operation"],
  streaming: ["request.streaming"],
  provider: ["provider.id", "provider.groups."],
  credential: ["credential.id"],
} as const

export type Subject = keyof typeof FIELDS
export const REQUEST_SUBJECTS: Subject[] = ["user", "organization", "model", "operation", "streaming"]

/** One of the values applies, or none of them. A group is written `g:id` and anything else `i:id`. */
export interface Term {
  subject: Subject
  not: boolean
  values: string[]
}

/** Expressions can only name groups with such an ID. */
export const nameable = (id: string) => /^\w+$/.test(id)

function formatTerm({ subject, not, values }: Term): string {
  const [field, groups] = FIELDS[subject]
  if (subject === "streaming") return `${not ? "!" : ""}${field}`
  const atoms = values.map((value) => (value.startsWith("g:") ? `${not ? "!" : ""}${groups}${value.slice(2)}` : `${field} ${not ? "!=" : "=="} ${JSON.stringify(value.slice(2))}`))
  return atoms.length > 1 ? `(${atoms.join(not ? " && " : " || ")})` : atoms.join("")
}

/** Nothing for a rule without conditions. */
export const formatTerms = (terms: Term[]): string | undefined => terms.map(formatTerm).filter(Boolean).join(" && ") || undefined

const ATOM = /\s*(!?)([A-Za-z][\w.]*)(?:\s*(==|!=)\s*("(?:[^"\\]|\\.)*"))?\s*/y

/** Null for an expression that is not a plain list of conditions. */
export function parseTerms(source: string | undefined): Term[] | null {
  const terms: Term[] = []
  if (!source?.trim()) return terms
  let at = 0
  const atom = (): Term | null => {
    ATOM.lastIndex = at
    const match = ATOM.exec(source)
    if (!match) return null
    at = ATOM.lastIndex
    const [, negated, name = "", op, literal] = match
    for (const subject of Object.keys(FIELDS) as Subject[]) {
      const [field, groups] = FIELDS[subject]
      if (subject === "streaming" ? name === field && !op : groups && name.startsWith(groups) && !op) {
        return { subject, not: !!negated, values: subject === "streaming" ? [] : [`g:${name.slice(groups!.length)}`] }
      }
      if (name === field && op && !negated && subject !== "streaming") return { subject, not: op === "!=", values: [`i:${JSON.parse(literal!) as string}`] }
    }
    return null
  }
  const skip = (text: string) => {
    if (!source.startsWith(text, at)) return false
    at += text.length
    return true
  }
  for (;;) {
    while (source[at] === " ") at += 1
    const open = skip("(")
    const first = atom()
    if (!first) return null
    while (open && !skip(")")) {
      const next = skip(first.not ? "&&" : "||") ? atom() : null
      if (!next || next.subject !== first.subject || next.not !== first.not) return null
      first.values.push(...next.values)
    }
    terms.push(first)
    while (source[at] === " ") at += 1
    if (at >= source.length) return terms
    if (!skip("&&")) return null
  }
}

/** Equal for all, so the weights decide. A rule needs it to undo a default order. */
const MEASURES = { weight: ["asc", ""], first_token: ["asc", "first_token_millis"], quota: ["desc", "remaining_quota"], active: ["asc", "active_requests"], reset: ["asc", "quota_reset_millis"] } as const
export type Measure = keyof typeof MEASURES
export const MEASURE_NAMES = Object.keys(MEASURES) as Measure[]
export type Level = "provider" | "credential"

export function measureOrder(level: Level, measure: Measure): Order {
  const [direction, name] = MEASURES[measure]
  const expression = name ? `${level}.${name}` : "0"
  return direction === "asc" ? { asc: expression } : { desc: expression }
}

/** Nothing for a formula. */
export const measureOf = (level: Level, order: Order) =>
  MEASURE_NAMES.find((measure) => JSON.stringify(measureOrder(level, measure)) === JSON.stringify(order))
