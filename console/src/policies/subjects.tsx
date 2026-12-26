import { useState } from "react"
import { useOrganizations, useUsers } from "@/api/queries"
import type { Audience, BudgetWindow, ConfigDocument, Condition, Constraint, ConstraintKind, LimitSide, Provider, QuotaScope, Selector } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { to } from "@/lib/router"
import { Button, Link } from "@/ui/controls"
import { Section } from "@/ui/page"
import { SearchBox } from "@/ui/provider-parts"
import { SearchableSelect } from "@/ui/searchable-select"
import { Table, type Column } from "@/ui/table"
import { namesOnly, type LimitRule } from "./applies"
import { NumberCell } from "./cell"
import { useConditionText } from "./condition"
import { AddButton, Rows } from "./fields"
import { LimitForm, newBudget, newLimit, useLimitRows, useLimitText, windowKind, type Editing, type WindowKind } from "./limits"
import {
  anyRequest, chargedCurrencies, editAccounting, editRules, freeId, fromNanos, isOnly, publicModels, put, selectAll, selectorMode, toNanos,
} from "./model"
import { Permissions } from "./permissions"
import { useText } from "./text"
import { AudienceForm, RestrictedObjects, type Entry } from "./visibility"

interface Props { document: ConfigDocument; edit: Edit }

/** Whom a row is about, as the rules select it. */
interface Subject {
  kind: "everyone" | "user" | "group" | "organization" | "provider"
  id: string
  name: string
  path?: string
}

const sideOf = ({ kind }: Subject): LimitSide => (kind === "provider" ? "upstream" : "caller")
const countedBy = ({ kind }: Subject): QuotaScope => (kind === "provider" || kind === "organization" ? kind : "user")

function whenOf({ kind, id }: Subject): Condition {
  const all = anyRequest()
  switch (kind) {
    case "everyone": return all
    case "user": return { ...all, users: { ...selectAll(), ids: [id] } }
    case "group": return { ...all, users: { ...selectAll(), groups: [id] } }
    case "organization": return { ...all, scope: { only: [id] } }
    case "provider": return { ...all, providers: { ...selectAll(), ids: [id] } }
  }
}

/** The rule selects this subject and nothing else, apart from public models. */
function isAbout({ kind, id }: Subject, { scope, users, keys, operations, credentials, providers, upstream_models }: Condition): boolean {
  if (keys || operations || credentials || selectorMode(upstream_models) !== "all") return false
  const everyUser = selectorMode(users) === "all"
  const everyProvider = selectorMode(providers) === "all"
  const excluded = users.exclude.ids.length + users.exclude.groups.length + providers.exclude.ids.length + providers.exclude.groups.length > 0
  if (excluded) return false
  switch (kind) {
    case "everyone": return scope === "any" && everyUser && everyProvider
    case "user": return scope === "any" && everyProvider && namesOnly(users, id)
    case "group": return scope === "any" && everyProvider && !users.ids?.length && users.groups?.length === 1 && users.groups[0] === id
    case "organization": return isOnly(scope, id) && everyUser && everyProvider
    case "provider": return scope === "any" && everyUser && namesOnly(providers, id)
  }
}

interface Limit { rule: LimitRule; constraint: Constraint }
type Measured = "rate" | "concurrent" | "budget"
const measured = (kind: ConstraintKind): Measured => ("rate" in kind ? "rate" : "concurrent" in kind ? "concurrent" : "budget")

/** The limits that a row shows: those on just its subject. */
function limitsAbout({ accounting: { rules, constraints } }: ConfigDocument, subject: Subject): Limit[] {
  return rules.limits.flatMap((rule) => {
    const constraint = constraints[rule.id]
    return constraint && !rule.disabled && !rule.managed_by && rule.then === sideOf(subject) && constraint.scope === countedBy(subject)
      && selectorMode(rule.when.public_models) === "all" && isAbout(subject, rule.when) ? [{ rule, constraint }] : []
  })
}

const whole = (text: string) => (/^[1-9]\d{0,8}$/.test(text) ? Number(text) : null)
const money = (text: string) => toNanos(text) || null
const PERIODS = ["day", "week", "month", "total"] as const
const zone = () => Intl.DateTimeFormat().resolvedOptions().timeZone
const periodOf = (kind: WindowKind): BudgetWindow => ({ calendar: kind === "total" ? "total" : { [kind]: zone() } }) as BudgetWindow

/** One kind of limit on one subject, typed in place. */
function LimitCell({ document, edit, subject, kind, open }: Props & { subject: Subject; kind: Measured; open: (limit: Editing) => void }) {
  const { say } = useText()
  const text = useLimitText()
  const found = limitsAbout(document, subject).filter(({ constraint }) => measured(constraint.kind) === kind)
  const label = `${subject.name}: ${say(`kind_${kind}`)}`
  const id = found[0]?.rule.id ?? freeId(document, `${subject.kind === "everyone" ? "everyone" : subject.id}-${kind}`)
  const set = (next: ConstraintKind | null) => editAccounting(edit, ({ rules, constraints: { [id]: _, ...others } }) => (next ? {
    constraints: { ...others, [id]: { scope: countedBy(subject), kind: next } },
    rules: { ...rules, limits: put(rules.limits, found[0]?.rule ?? { id, disabled: false, when: whenOf(subject), then: sideOf(subject) }) },
  } : { constraints: others, rules: { ...rules, limits: rules.limits.filter((rule) => rule.id !== id) } }))
  const [first] = found
  const value = first?.constraint.kind
  const other = found.length > 1 || (value && ("rate" in value ? value.rate.seconds !== 60 : "budget" in value && !("money" in value.budget.measure)))
  if (first && other) return <span className="cell-list">{found.map(({ rule, constraint }) =>
    <Button key={rule.id} variant="quiet" onClick={() => open({ rule, constraint, isNew: false, provider: document.providers.find(({ id }) => subject.kind === "provider" && id === subject.id) })}>{text(constraint.kind)}</Button>)}</span>
  if (kind !== "budget") {
    const maximum = value && ("rate" in value ? value.rate.maximum : "concurrent" in value ? value.concurrent.maximum : null)
    return <NumberCell key={maximum} label={label} value={maximum ? String(maximum) : ""} placeholder="–" parse={whole}
      onChange={(next) => set(next === null ? null : kind === "rate" ? { rate: { maximum: next, seconds: 60 } }
        : { concurrent: { ttl_secs: value && "concurrent" in value ? value.concurrent.ttl_secs : 60, maximum: next } })} />
  }
  const budget = value && "budget" in value ? value.budget : null
  const start = newBudget(document)
  const currency = budget && "money" in budget.measure ? budget.measure.money : chargedCurrencies(document)[0] ?? "USD"
  const window = budget && windowKind(budget.window)
  return <span className="cell-budget">
    <NumberCell key={budget?.maximum} label={label} value={budget ? fromNanos(budget.maximum) : ""} placeholder="–" parse={money}
      onChange={(maximum) => set(maximum === null ? null : { budget: {
        ...(budget ?? { enforcement: "soft", window: "budget" in start ? start.budget.window : periodOf("month") }), measure: { money: currency }, maximum,
      } })} />
    {budget && window && <select aria-label={`${label}, ${say("window")}`} value={window} onChange={(event) =>
      set({ budget: { ...budget, window: periodOf(event.target.value as WindowKind) } })}>
      {[...PERIODS, ...((PERIODS as readonly string[]).includes(window) ? [] : [window])].map((item) =>
        <option key={item} value={item}>{say(`period_${item}`, { currency })}</option>)}
    </select>}
  </span>
}

const EVERY = "*"

/** The public models of a caller. Only a rule of its own can be changed here. */
function ModelsCell({ document, edit, subject, groups }: Props & { subject: Subject; groups: string[] }) {
  const { say } = useText()
  const { permissions } = document.accounting.rules
  const own = permissions.filter((rule) => !rule.managed_by && isAbout(subject, rule.when))
  const shared = permissions.filter((rule) => {
    const { scope, users } = rule.when
    if (rule.disabled || own.includes(rule)) return false
    if (subject.kind === "organization") return scope === "any" || (typeof scope !== "string" && "except" in scope && !scope.except.includes(subject.id)) || (typeof scope !== "string" && "only" in scope && scope.only.includes(subject.id))
    if (subject.kind === "everyone") return scope === "any" && selectorMode(users) === "all"
    return typeof scope === "string" && !(subject.kind === "user" && (users.exclude.ids.includes(subject.id) || users.exclude.groups.some((id) => groups.includes(id))))
      && ((!users.ids && !users.groups) || (subject.kind === "user" && users.ids?.includes(subject.id)) || users.groups?.some((id) => groups.includes(id)))
  })
  const everything = ({ when, then, disabled }: (typeof permissions)[number]) => !disabled && then.effect === "allow" && !when.keys && !when.operations && !when.credentials
    && (subject.kind !== "organization" || selectorMode(when.users) === "all")
    && [when.public_models, when.providers, when.upstream_models].every((item) => selectorMode(item as Selector<unknown>) === "all")
  const [rule] = own
  const editable = own.length < 2 && (!rule || (!rule.disabled && rule.then.effect === "allow" && !rule.when.public_models.groups && selectorMode(rule.when.public_models) !== "except"
    && !rule.when.public_models.exclude.ids.length && !rule.when.public_models.exclude.groups.length))
  if (shared.some(({ then }) => then.effect === "deny") || !editable) return <span>{say("models_conditional")}</span>
  if (shared.some(everything)) return <span>{say("models_all")}</span>
  const value = rule ? rule.when.public_models.ids ?? [EVERY] : []
  if (!rule && shared.length) return <span>{say("models_conditional")}</span>
  return <SearchableSelect id={`models-${subject.kind}-${subject.id}`} multiple empty={say("models_none")} label={`${subject.name}: ${say("part_public_models")}`} value={value}
    options={[{ value: EVERY, label: say("models_all") }, ...publicModels(document).map((id) => ({ value: id, label: id }))]}
    onChange={(next) => {
      const every = next.includes(EVERY) && (!value.includes(EVERY) || next.length === 1)
      const ids = next.filter((id) => id !== EVERY)
      editRules(edit, "permissions", (rules) => {
        if (!every && !ids.length) return rules.filter(({ id }) => id !== rule?.id)
        return put(rules, {
          ...(rule ?? { id: freeId(document, `${subject.kind === "everyone" ? "everyone" : subject.id}-access`), disabled: false, then: { effect: "allow", priority: 0 } }),
          when: { ...whenOf(subject), public_models: every ? selectAll() : { ...selectAll(), ids } },
        })
      })
    }} />
}

/** Limits with conditions, or on several subjects at once. */
function OtherLimits({ document, edit, side, subjects, open }: Props & { side: LimitSide; subjects: Subject[]; open: (limit: Editing) => void }) {
  const { say } = useText()
  const row = useLimitRows({ document, edit }, open)
  const shown = new Set(subjects.flatMap((subject) => limitsAbout(document, subject)).map(({ rule }) => rule.id))
  const rules = document.accounting.rules.limits.filter((rule) => rule.then === side && !shown.has(rule.id))
  return (
    <Section title={say("limits_other")} tools={<AddButton onClick={() => open(newLimit(document, side))}>{say("limit_add")}</AddButton>}>
      {rules.length > 0 && <Rows label={say("limits_other")} rows={rules.map((rule) => row(rule))} />}
    </Section>
  )
}

function useLimitColumns(props: Props, open: (limit: Editing) => void): Column<Subject>[] {
  const { say } = useText()
  const currency = chargedCurrencies(props.document)[0] ?? "USD"
  return (["budget", "rate", "concurrent"] as const).map((kind) => ({
    id: kind, label: say(`column_${kind}`, { currency }), numeric: kind !== "budget", cell: (subject) => <LimitCell {...props} subject={subject} kind={kind} open={open} />,
  }))
}

/** What each caller may use, and how much. */
export function Callers(props: Props) {
  const { say } = useText()
  const { document } = props
  const [search, setSearch] = useState("")
  const [editing, setEditing] = useState<Editing | null>(null)
  const limits = useLimitColumns(props, setEditing)
  const users = useUsers().data ?? []
  const organizations = useOrganizations().data?.pages.flatMap((page) => page.items) ?? []
  const groups = document.accounting.rules.groups.users
  const subjects: Subject[] = [
    { kind: "everyone", id: "", name: say("each_user") },
    ...users.map(({ id, username }): Subject => ({ kind: "user", id, name: username, path: to("users", id) })),
    ...groups.map(({ id, name }): Subject => ({ kind: "group", id, name: name || id })),
    ...organizations.map(({ id, name }): Subject => ({ kind: "organization", id, name: name || id, path: to("organizations", id) })),
  ]
  const words = search.toLowerCase().trim()
  const columns: Column<Subject>[] = [
    { id: "name", label: say("column_name"), primary: true, cell: ({ name, path }) => (path ? <Link to={path}>{name}</Link> : name) },
    { id: "kind", label: say("column_kind"), cell: ({ kind }) => (kind === "everyone" || kind === "provider" ? "" : say(`subject_${kind}`)) },
    { id: "models", label: say("column_models"), cell: (subject) =>
      <ModelsCell {...props} subject={subject} groups={subject.kind === "group" ? [subject.id] : groups.filter(({ members }) => members.includes(subject.id)).map(({ id }) => id)} /> },
    ...limits,
  ]
  return (
    <>
      {subjects.length > 10 && <SearchBox className="mb-4 max-w-xs" label={say("find")} value={search} onChange={setSearch} />}
      <Table label={say("callers")} columns={columns} rows={subjects.filter(({ name, id }) => `${name} ${id}`.toLowerCase().includes(words))} rowKey={({ kind, id }) => `${kind} ${id}`} scope={words} />
      <OtherLimits {...props} side="caller" subjects={subjects} open={setEditing} />
      <Permissions {...props} />
      {editing && <LimitForm {...props} {...editing} onClose={() => setEditing(null)} />}
    </>
  )
}

/** How much goes to each provider, and who may use it. */
export function Upstreams(props: Props) {
  const { say } = useText()
  const { document, edit } = props
  const describe = useConditionText(document)
  const [search, setSearch] = useState("")
  const [editing, setEditing] = useState<Editing | null>(null)
  const [audience, setAudience] = useState<Entry | null>(null)
  const limits = useLimitColumns(props, setEditing)
  const words = search.toLowerCase().trim()
  const nameOf = ({ id, name }: Provider) => name || id
  const subjects = document.providers.map((provider): Subject => ({ kind: "provider", id: provider.id, name: nameOf(provider), path: to("providers", provider.id) }))
  const restricted = document.accounting.rules.visibility.providers
  const who = ({ scope, users }: Audience) => [...describe.scope(scope), ...describe.users(users)].join(" · ")
  const columns: Column<Subject>[] = [
    { id: "name", label: say("part_providers"), primary: true, cell: ({ name, path }) => <Link to={path!}>{name}</Link> },
    { id: "who", label: say("column_who"), cell: ({ id, name }) => {
      const current = restricted[id]
      return <Button variant="quiet" className="cell-button" onClick={() => setAudience({ kind: "providers", id, name, audience: current ?? { scope: "any", users: selectAll() } })}>
        {(current && who(current)) || say("each_user")}</Button>
    } },
    ...limits,
  ]
  return (
    <>
      {subjects.length > 10 && <SearchBox className="mb-4 max-w-xs" label={say("find")} value={search} onChange={setSearch} />}
      <Table label={say("part_providers")} columns={columns} rows={subjects.filter(({ name, id }) => `${name} ${id}`.toLowerCase().includes(words))} rowKey={({ id }) => id} scope={words} />
      <OtherLimits {...props} side="upstream" subjects={subjects} open={setEditing} />
      <RestrictedObjects document={document} edit={edit} />
      {editing && <LimitForm {...props} {...editing} onClose={() => setEditing(null)} />}
      {audience && <AudienceForm entry={audience} document={document} edit={edit} onClose={() => setAudience(null)} />}
    </>
  )
}
