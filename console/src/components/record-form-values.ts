import type { OptionSource } from "@/components/searchable-select"
import type { ProxyScope } from "@/components/proxy-control"
import { fromLocalInput, toLocalInput } from "@/lib/format"

export type FieldKind = "text" | "password" | "number" | "switch" | "select" | "searchable" | "lines" | "datetime" | "json" | "proxy"

export type FormField = {
  /** The DTO field name, and the i18n key under `fields.`. */
  name: string
  allowCustom?: boolean
  emptyValue?: string
  emptyLabel?: string
  proxyScope?: (original?: Record<string, unknown>) => ProxyScope
  label?: string
  description?: string
  /** Where the value is looked up, opened in a new tab from beside the label. */
  link?: { href: string; label: string }
  kind: FieldKind
  /** Initial value for a switch on a new record; enabled switches default on. */
  defaultChecked?: boolean
  /** Choices for `select`, labelled from `values.<option>`. */
  options?: ReadonlyArray<string>
  /** Choices whose labels are data rather than translations — a row's name. */
  choices?: ReadonlyArray<{ value: string; label: string }>
  /** A function when the options depend on another field, such as a provider. */
  source?: OptionSource | ((values: FormValues) => OptionSource)
  /** Shown but locked, and emptied, while this holds. */
  disabled?: (values: FormValues) => boolean
  /** Left out of the form and of the body while this holds. */
  hidden?: (values: FormValues) => boolean
  /** Refuse an empty value on a create. */
  required?: boolean
  /** Offered when creating and not when editing: the column is immutable. */
  createOnly?: boolean
  /**
   * A `searchable` that picks several on a create, written as an array for the
   * page's `expand` to fan out into one row each; an edit still picks one.
   */
  multiple?: boolean
  /** The patch clears this column with `null` rather than omitting it. */
  nullable?: boolean
  /** Parse an input using the form's current values. */
  parse?: (text: string, values: FormValues) => unknown
}

export type FormValues = Record<string, string | boolean>

export function readValue(field: FormField, row: Record<string, unknown> | undefined): string | boolean {
  const raw = row?.[field.name]
  if (field.kind === "switch") return raw === undefined || raw === null ? field.defaultChecked ?? true : Boolean(raw)
  if (raw === undefined || raw === null) return ""
  if (field.kind === "json" || field.kind === "proxy") return JSON.stringify(raw, null, 2)
  if (field.kind === "lines") return Array.isArray(raw) ? raw.join("\n") : String(raw)
  if (field.kind === "datetime") return typeof raw === "number" ? toLocalInput(raw) : ""
  return String(raw)
}

function writeValue(field: FormField, value: string | boolean, values: FormValues): unknown {
  if (field.kind === "switch") return Boolean(value)
  const text = String(value)
  if (field.kind === "lines" || field.multiple) {
    const entries = text.split("\n").map((line) => line.trim()).filter(Boolean)
    return entries.length ? entries : null
  }
  if (!text.trim()) return null
  if (field.parse) return field.parse(text, values)
  if (field.kind === "json" || field.kind === "proxy") return JSON.parse(text) as unknown
  if (field.kind === "number") {
    const parsed = Number(text)
    return Number.isFinite(parsed) ? parsed : null
  }
  if (field.kind === "datetime") return fromLocalInput(text)
  return text
}

/** A create body: whatever the operator actually filled in. */
export function buildWrite(fields: ReadonlyArray<FormField>, values: FormValues) {
  const body: Record<string, unknown> = {}
  for (const field of fields) {
    const value = writeValue(field, values[field.name], values)
    if (value !== null) body[field.name] = value
  }
  return body
}

/** A patch body: only what changed, with `null` meaning "clear it". */
export function buildPatch(
  fields: ReadonlyArray<FormField>,
  values: FormValues,
  original: Record<string, unknown> | undefined,
) {
  const body: Record<string, unknown> = {}
  for (const field of fields) {
    if (field.createOnly) continue
    const before = readValue(field, original)
    if (values[field.name] === before) continue
    // An edit picks one value even from a field that picks several on a create.
    const value = writeValue({ ...field, multiple: false }, values[field.name], values)
    // A non-nullable column has nothing to say about an emptied input; the
    // server would reject `null` anyway, so it is left alone.
    if (value === null && !field.nullable) continue
    body[field.name] = value
  }
  return body
}

/** One create per combination of the named array fields; an absent one stays absent. */
export function expandProduct(body: Record<string, unknown>, names: ReadonlyArray<string>) {
  return names.reduce<Record<string, unknown>[]>((bodies, name) => {
    const picked = body[name]
    if (!Array.isArray(picked)) return bodies
    return bodies.flatMap(row => picked.map(value => ({ ...row, [name]: value })))
  }, [body])
}

/** One create per picked value, naming only that field: a rule with one subject. */
export function expandEach(body: Record<string, unknown>, names: ReadonlyArray<string>) {
  const base = { ...body }
  for (const name of names) delete base[name]
  const bodies = names.flatMap(name => Array.isArray(body[name]) ? body[name].map(value => ({ ...base, [name]: value })) : [])
  return bodies.length ? bodies : [base]
}
