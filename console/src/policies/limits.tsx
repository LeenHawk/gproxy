import { useState } from "react"
import type { BudgetWindow, Condition, ConfigDocument, Constraint, ConstraintKind, Measure, PolicyRules, QuotaScope } from "@/api/types"
import { EnforcementValues, QuotaScopeValues } from "@/api/generated"
import type { Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { NumberField, SelectField, TextField } from "@/ui/controls"
import { RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, AmountField, DurationField, Form, IdField, MetricField, Notice, Rows, TimeField, useMetric, useSpan, type Row } from "./fields"
import { anyRequest, currencies, editAccounting, freeId, fromNanos, idTaken, neverMatches, put, type ScopeMode } from "./model"
import { useText } from "./text"

// A limit is a constraint and the rule of the same ID that says when it counts.

type LimitRule = PolicyRules["limits"][number]
interface Props { document: ConfigDocument; edit: Edit }
interface Limit { rule: LimitRule; constraint: Constraint }

const isSupply = (scope: QuotaScope) => scope === "credential" || scope === "account"
const CALLER_PARTS: Part[] = ["scope", "users", "keys", "public_models", "operations", "providers"]
const SUPPLY_PARTS: Part[] = ["credentials", "providers", "upstream_models", "operations", "public_models"]

/** Callers without the counted subject would be refused, so the rule must not match them. */
function scopesFor(scope: QuotaScope): ScopeMode[] | undefined {
  if (scope === "personal") return ["personal"]
  return scope === "organization" || scope === "member" ? ["only"] : undefined
}

const WINDOWS = ["day", "week", "month", "rolling", "first_use", "total", "fixed"] as const
type WindowKind = (typeof WINDOWS)[number]
function windowKind(window: BudgetWindow): WindowKind {
  if (!("calendar" in window)) return "rolling" in window ? "rolling" : "first_use"
  const { calendar } = window
  return typeof calendar === "string" ? "total" : "day" in calendar ? "day" : "week" in calendar ? "week" : "month" in calendar ? "month" : "fixed"
}
const zoneOf = (window: BudgetWindow): string =>
  "calendar" in window && typeof window.calendar === "object" && !("fixed" in window.calendar) ? Object.values(window.calendar)[0] as string : "UTC"

function useLimitText() {
  const { say } = useText()
  const metric = useMetric()
  const span = useSpan()
  const format = useFormat()
  const window = (value: BudgetWindow): string => {
    if (!("calendar" in value)) return "rolling" in value
      ? say("window_text_rolling", { span: span(value.rolling.seconds) })
      : say("window_text_first_use", { span: span(value.first_use.seconds) })
    const kind = windowKind(value)
    if (kind === "total") return say("window_text_total")
    if (typeof value.calendar === "object" && "fixed" in value.calendar) return say("window_text_fixed", {
      span: span(value.calendar.fixed.duration_ms / 1000), time: format.dateTime(value.calendar.fixed.anchor_ms),
    })
    return say(`window_text_${kind as "day" | "week" | "month"}`, { zone: zoneOf(value) })
  }
  return (kind: ConstraintKind): string => {
    if ("rate" in kind) return say("limit_rate", { maximum: format.number(kind.rate.maximum), span: span(kind.rate.seconds) })
    if ("concurrent" in kind) return say("limit_concurrent", { maximum: format.number(kind.concurrent.maximum) })
    if (!("budget" in kind)) return say("newer")
    const { measure, maximum } = kind.budget
    const amount = "money" in measure ? `${fromNanos(maximum)} ${measure.money}` : `${format.number(maximum)} ${metric(measure.quantity)}`
    return say("limit_budget", { amount, window: window(kind.budget.window) })
  }
}

const isKnown = ({ kind }: Constraint) => "rate" in kind || "concurrent" in kind || "budget" in kind

export function Limits({ document, edit }: Props) {
  const { say } = useText()
  const describe = useConditionText(document)
  const limitText = useLimitText()
  const [editing, setEditing] = useState<(Limit & { isNew: boolean }) | null>(null)
  const { rules: { limits }, constraints } = document.accounting
  const used = currencies(document)
  const setRules = (change: (rules: LimitRule[]) => LimitRule[]) =>
    editAccounting(edit, ({ rules }) => ({ rules: { ...rules, limits: change(rules.limits) } }))

  const rows = limits.map((rule): Row => {
    const constraint = constraints[rule.id]
    const budget = constraint && "budget" in constraint.kind ? constraint.kind.budget : null
    const unpaid = budget && "money" in budget.measure && budget.enforcement !== "notify" && !used.includes(budget.measure.money)
    return {
      id: rule.id,
      title: constraint ? limitText(constraint.kind) : say("limit_missing"),
      details: [
        ...(constraint ? [say("counted_text", { subject: say(`counted_${constraint.scope}`) })] : []),
        describe.all(rule.when).join(" · ") || say("every_request"),
        ...(budget ? [say(`enforcement_${budget.enforcement}`)] : []),
      ],
      notes: [
        ...(!constraint ? [say("limit_missing_body")] : []),
        ...(unpaid ? [say("currency_unused", { list: used.join(", ") || "–" })] : []),
        ...(budget?.enforcement === "strict" && !("quantity" in budget.measure && budget.measure.quantity === "requests") ? [say("strict_note")] : []),
        ...(neverMatches(rule.when) ? [say("never_matches")] : []),
      ],
      disabled: rule.disabled,
      managedBy: rule.managed_by,
      edit: rule.managed_by || (constraint && !isKnown(constraint)) ? undefined
        : () => setEditing({ rule, constraint: constraint ?? { scope: "user", kind: { rate: { maximum: 60, seconds: 60 } } }, isNew: false }),
      items: rule.managed_by ? [] : [{
        label: say(rule.disabled ? "enable" : "disable"),
        onSelect: () => setRules((list) => put(list, { ...rule, disabled: !rule.disabled })),
      }],
      remove: rule.managed_by ? undefined : {
        body: say("limit_delete"),
        run: () => editAccounting(edit, (accounting) => {
          const { [rule.id]: _, ...others } = accounting.constraints
          return { constraints: others, rules: { ...accounting.rules, limits: accounting.rules.limits.filter(({ id }) => id !== rule.id) } }
        }),
      },
    }
  })
  return (
    <Section title={say("limits")} note={say("limits_note")} tools={<AddButton onClick={() => setEditing({
      isNew: true,
      rule: { id: freeId(document, "limit"), disabled: false, when: anyRequest(), then: "caller" },
      constraint: { scope: "user", kind: { rate: { maximum: 60, seconds: 60 } } },
    })}>{say("limit_add")}</AddButton>}>
      {rows.length ? <Rows label={say("limits")} rows={rows} /> : <p className="hint">{say("limits_none")}</p>}
      {editing && <LimitForm {...editing} document={document} edit={edit} onClose={() => setEditing(null)} />}
    </Section>
  )
}

function LimitForm({ document, edit, isNew, onClose, ...start }: Props & Limit & { isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [{ rule, constraint }, setValue] = useState<Limit>(start)
  const { scope, kind } = constraint
  const setWhen = (when: Condition) => setValue({ constraint, rule: { ...rule, when } })
  const setKind = (next: ConstraintKind) => setValue({ rule, constraint: { ...constraint, kind: next } })
  const setScope = (next: QuotaScope) => {
    const supply = isSupply(next)
    const { credentials: _, ...when } = rule.when
    const fixed = scopesFor(next)?.[0]
    const account = fixed === "personal" ? "personal" : fixed === "only" ? (typeof when.scope !== "string" && "only" in when.scope ? when.scope : { only: [] })
      : when.scope === "personal" ? "any" : when.scope
    // Conditions the other side cannot check would make the gateway refuse the revision.
    const nextWhen: Condition = supply === isSupply(scope)
      ? { ...rule.when, scope: account }
      : { ...anyRequest(), public_models: when.public_models, providers: when.providers, ...(when.operations && { operations: when.operations }), scope: account }
    setValue({ constraint: { ...constraint, scope: next }, rule: { ...rule, then: supply ? "upstream" : "caller", when: nextWhen } })
  }
  const budget = "budget" in kind ? kind.budget : null
  const problem = neverMatches(rule.when) ? say("choose_missing") : undefined
  return (
    <Form title={say(isNew ? "limit_add" : "limit_edit")} onClose={onClose} problem={problem}
      onSave={() => editAccounting(edit, (accounting) => ({
        constraints: { ...accounting.constraints, [rule.id]: constraint },
        rules: { ...accounting.rules, limits: put(accounting.rules.limits, rule) },
      }))}>
      <RadioEntries label={say("limit_kind")} value={"rate" in kind ? "rate" : "concurrent" in kind ? "concurrent" : "budget"}
        options={(["rate", "concurrent", "budget"] as const).map((value) => ({ value, label: say(`kind_${value}`), hint: say(`kind_${value}_hint`) }))}
        onChange={(next) => setKind(next === "rate" ? { rate: { maximum: 60, seconds: 60 } }
          : next === "concurrent" ? { concurrent: { maximum: 5, ttl_secs: 60 } }
            : { budget: { measure: { money: currencies(document)[0] ?? "USD" }, maximum: 10_000_000_000, enforcement: "soft", window: { calendar: { month: Intl.DateTimeFormat().resolvedOptions().timeZone } } } })} />
      <SelectField label={say("counted")} hint={say(`counted_${scope}_hint`)} value={scope} onChange={(next) => setScope(next as QuotaScope)}
        options={QuotaScopeValues.map((value) => ({ value, label: say(`counted_${value}`) }))} />
      {"rate" in kind && <div className="form-grid">
        <NumberField required min={1} label={say("requests")} value={kind.rate.maximum || null} onChange={(maximum) => setKind({ rate: { ...kind.rate, maximum: maximum ?? 0 } })} />
        <DurationField label={say("within")} value={kind.rate.seconds} onChange={(seconds) => setKind({ rate: { ...kind.rate, seconds } })} />
      </div>}
      {"concurrent" in kind && <div className="form-grid">
        <NumberField required min={1} max={4_294_967_295} label={say("at_once")} value={kind.concurrent.maximum || null}
          onChange={(maximum) => setKind({ concurrent: { ...kind.concurrent, maximum: maximum ?? 0 } })} />
        <DurationField label={say("lease")} hint={say("lease_hint")} value={kind.concurrent.ttl_secs} onChange={(ttl_secs) => setKind({ concurrent: { ...kind.concurrent, ttl_secs } })} />
      </div>}
      {budget && <BudgetFields value={budget} currencies={currencies(document)} onChange={(next) => setKind({ budget: next })} />}
      <h3>{say("applies_to")}</h3>
      <ConditionFields key={isSupply(scope) ? "supply" : "caller"} document={document} value={rule.when} onChange={setWhen} scopes={scopesFor(scope)}
        parts={isSupply(scope) ? SUPPLY_PARTS : scope === "personal" ? CALLER_PARTS.slice(1) : CALLER_PARTS} />
      <IdField value={rule.id} isNew={isNew} taken={idTaken(document, rule.id)} onChange={(id) => setValue({ constraint, rule: { ...rule, id } })} />
    </Form>
  )
}

type Budget = Extract<ConstraintKind, { budget: unknown }>["budget"]

function BudgetFields({ value, currencies: known, onChange }: { value: Budget; currencies: string[]; onChange: (value: Budget) => void }) {
  const { say } = useText()
  const { measure, window } = value
  const countsRequests = "quantity" in measure && measure.quantity === "requests"
  const set = (next: Partial<Budget>) => onChange({ ...value, ...next })
  // A strict budget reserves an upper bound, which only a request count always has.
  const setMeasure = (next: Measure, maximum = value.maximum) => set({
    measure: next, maximum, enforcement: value.enforcement === "strict" && !("quantity" in next && next.quantity === "requests") ? "soft" : value.enforcement,
  })
  const modes = EnforcementValues.filter((mode) => mode !== "strict" || countsRequests || value.enforcement === "strict")
  const unused = "money" in measure && value.enforcement !== "notify" && !known.includes(measure.money)
  return (
    <>
      <div className="form-grid">
        <SelectField label={say("measure")} value={"money" in measure ? "money" : "quantity"}
          options={[{ value: "money", label: say("measure_money") }, { value: "quantity", label: say("measure_quantity") }]}
          onChange={(next) => (next === "money" ? setMeasure({ money: known[0] ?? "USD" }, 10_000_000_000) : setMeasure({ quantity: "output_tokens" }, 1_000_000))} />
        {"money" in measure
          ? <>
              <TextField required code label={say("currency")} suggestions={known}
                value={measure.money} onChange={(money) => setMeasure({ money })} />
              <AmountField label={say("maximum")} currency={measure.money} value={value.maximum < 0 ? null : value.maximum} onChange={(maximum) => set({ maximum: maximum ?? -1 })} />
            </>
          : <>
              <MetricField label={say("quantity")} value={measure.quantity} onChange={(quantity) => setMeasure({ quantity })} />
              <NumberField required label={say("maximum")} value={value.maximum < 0 ? null : value.maximum} onChange={(maximum) => set({ maximum: maximum ?? -1 })} />
            </>}
      </div>
      {unused && <Notice>{say("currency_unused", { list: known.join(", ") || "–" })}</Notice>}
      <WindowFields value={window} onChange={(next) => set({ window: next })} />
      <RadioEntries label={say("enforcement")} value={value.enforcement} onChange={(next) => set({ enforcement: next as Budget["enforcement"] })}
        options={modes.map((mode) => ({ value: mode, label: say(`enforcement_${mode}`), hint: say(`enforcement_${mode}_hint`) }))} />
      {value.enforcement === "strict" && !countsRequests && <Notice>{say("strict_note")}</Notice>}
    </>
  )
}

function isZone(zone: string): boolean {
  try {
    new Intl.DateTimeFormat("en", { timeZone: zone })
    return !/^[+-]/.test(zone)
  } catch {
    return false
  }
}

function WindowFields({ value, onChange }: { value: BudgetWindow; onChange: (value: BudgetWindow) => void }) {
  const { say } = useText()
  const kind = windowKind(value)
  const zone = zoneOf(value)
  const calendar = (next: "day" | "week" | "month", timeZone: string): BudgetWindow => ({
    calendar: next === "day" ? { day: timeZone } : next === "week" ? { week: timeZone } : { month: timeZone },
  })
  const change = (next: WindowKind) => {
    if (next === "rolling") onChange({ rolling: { seconds: 86_400 } })
    else if (next === "first_use") onChange({ first_use: { seconds: 18_000 } })
    else if (next === "total") onChange({ calendar: "total" })
    else if (next === "fixed") onChange({ calendar: { fixed: { anchor_ms: new Date().setHours(0, 0, 0, 0), duration_ms: 30 * 86_400_000 } } })
    else onChange(calendar(next, zone))
  }
  const fixed = "calendar" in value && typeof value.calendar === "object" && "fixed" in value.calendar ? value.calendar.fixed : null
  return (
    <div className="form-grid">
      <SelectField label={say("window")} hint={say(`window_${kind}_hint`)} value={kind} onChange={(next) => change(next as WindowKind)}
        options={WINDOWS.map((item) => ({ value: item, label: say(`window_${item}`) }))} />
      {(kind === "day" || kind === "week" || kind === "month") && <TextField required label={say("zone")} suggestions={["UTC", ...Intl.supportedValuesOf("timeZone")]}
        error={isZone(zone) ? undefined : say("zone_wrong")} value={zone} onChange={(next) => onChange(calendar(kind, next))} />}
      {"rolling" in value && <DurationField key="rolling" label={say("length")} value={value.rolling.seconds} onChange={(seconds) => onChange({ rolling: { seconds } })} />}
      {"first_use" in value && <DurationField key="first" label={say("length")} value={value.first_use.seconds} onChange={(seconds) => onChange({ first_use: { seconds } })} />}
      {fixed && <>
        <TimeField label={say("anchor")} value={fixed.anchor_ms} onChange={(anchor_ms) => onChange({ calendar: { fixed: { ...fixed, anchor_ms } } })} />
        <DurationField label={say("length")} value={fixed.duration_ms / 1000} onChange={(seconds) => onChange({ calendar: { fixed: { ...fixed, duration_ms: seconds * 1000 } } })} />
      </>}
    </div>
  )
}
