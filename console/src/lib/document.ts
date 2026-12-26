// Structural comparison and three-way merge of configuration documents.
// Lists whose entries carry an ID are treated as maps with an order, so two
// people adding different providers do not collide.

export type Path = (string | number)[]
type Json = unknown
type Dict = Record<string, Json>

const isDict = (value: Json): value is Dict =>
  typeof value === "object" && value !== null && !Array.isArray(value)

export function equal(a: Json, b: Json): boolean {
  if (a === b) return true
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((item, i) => equal(item, b[i]))
  }
  if (!isDict(a) || !isDict(b)) return false
  const keys = Object.keys(a)
  return keys.length === Object.keys(b).length && keys.every((key) => key in b && equal(a[key], b[key]))
}

function entryKey(item: Json): string | null {
  if (!isDict(item)) return null
  // A rewrite goes by its name, and the use of a rule set by that set.
  const id = item.id ?? item.rule_set ?? ("request" in item || "response" in item ? item.name : null)
  if (typeof id !== "string") return null
  return typeof item.version === "number" ? `${id}@${item.version}` : id
}

/** Null unless every entry has a unique key. */
function keyed(list: Json[]): Map<string, Json> | null {
  const map = new Map<string, Json>()
  for (const item of list) {
    const key = entryKey(item)
    if (key === null || map.has(key)) return null
    map.set(key, item)
  }
  return map
}

export interface Change {
  path: Path
  /** Undefined if the value was added. */
  before?: Json
  /** Undefined if the value was removed. */
  after?: Json
  /** The same entries in another order, which matters for rules. */
  reordered?: boolean
}

const commonOrder = (keys: Iterable<string>, other: Map<string, Json>) => [...keys].filter((key) => other.has(key))

export function diff(before: Json, after: Json, path: Path = []): Change[] {
  if (equal(before, after)) return []
  if (isDict(before) && isDict(after)) {
    const keys = new Set([...Object.keys(before), ...Object.keys(after)])
    return [...keys].flatMap((key) => diff(before[key], after[key], [...path, key]))
  }
  if (Array.isArray(before) && Array.isArray(after)) {
    const [a, b] = [keyed(before), keyed(after)]
    if (a && b) {
      const changes = [...new Set([...a.keys(), ...b.keys()])]
        .flatMap((key) => diff(a.get(key), b.get(key), [...path, key]))
      const [old, next] = [commonOrder(a.keys(), b), commonOrder(b.keys(), a)]
      if (!equal(old, next)) changes.push({ path, before: old, after: next, reordered: true })
      return changes
    }
  }
  return [{ path, before, after }]
}

export interface Conflict {
  path: Path
  mine: Json
  theirs: Json
}

/** `value` keeps `mine` wherever both sides changed the same place. */
export function merge(base: Json, mine: Json, theirs: Json, path: Path = []): { value: Json; conflicts: Conflict[] } {
  if (equal(mine, theirs) || equal(base, theirs)) return { value: mine, conflicts: [] }
  if (equal(base, mine)) return { value: theirs, conflicts: [] }
  const conflicts: Conflict[] = []
  const at = (key: string, b: Json, m: Json, t: Json) => {
    const merged = merge(b, m, t, [...path, key])
    conflicts.push(...merged.conflicts)
    return merged.value
  }
  if (isDict(base) && isDict(mine) && isDict(theirs)) {
    const value: Dict = {}
    for (const key of new Set([...Object.keys(theirs), ...Object.keys(mine)])) {
      const merged = at(key, base[key], mine[key], theirs[key])
      if (merged !== undefined) value[key] = merged
    }
    return { value, conflicts }
  }
  if (Array.isArray(base) && Array.isArray(mine) && Array.isArray(theirs)) {
    const [b, m, t] = [keyed(base), keyed(mine), keyed(theirs)]
    if (b && m && t) {
      const reordered = (side: Map<string, Json>) => !equal(commonOrder(side.keys(), b), commonOrder(b.keys(), side))
      if (reordered(m) && reordered(t)) return { value: mine, conflicts: [{ path, mine, theirs }] }
      const [first, second] = reordered(m) ? [m, t] : [t, m]
      const value = [...new Set([...first.keys(), ...second.keys()])]
        .map((key) => at(key, b.get(key), m.get(key), t.get(key)))
        .filter((item) => item !== undefined)
      return { value, conflicts }
    }
  }
  return { value: mine, conflicts: [{ path, mine, theirs }] }
}

/** Replace the value at a path made by `merge`. Undefined removes it. */
export function assign(root: Json, path: Path, value: Json): Json {
  const [head, ...rest] = path
  if (head === undefined) return value
  if (Array.isArray(root)) {
    const index = root.findIndex((item) => entryKey(item) === head)
    const next = assign(root[index], rest, value)
    if (index < 0) return next === undefined ? root : [...root, next]
    return next === undefined ? root.filter((_, i) => i !== index) : root.map((item: Json, i) => (i === index ? next : item))
  }
  const { [head]: current, ...others } = root as Dict
  const next = assign(current, rest, value)
  return next === undefined ? others : { ...(root as Dict), [head]: next }
}

/** Whether an integer would be written back as it was read. Above 2^53 only some are. */
export const survives = (digits: string) => String(Number(digits)) === digits

/** Whether parsing this JSON rounds an integer. Never publish the result then. */
export function hasRoundedNumber(json: string): boolean {
  for (const [token] of json.matchAll(/"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g)) {
    if (/^-?\d{16,}$/.test(token) && !survives(token)) return true
  }
  return false
}
