import { Power, PowerOff } from "lucide-react"
import { useState } from "react"
import type { BudgetWindow, ConfigDocument, Constraint, ConstraintKind, LimitSide, Measure, Provider, QuotaScope } from "@/api/types"
import { EnforcementValues, QuotaScopeValues } from "@/api/generated"
import { advanced } from "@/lib/advanced"
import type { Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { useStore } from "@/lib/store"
import { NumberField, SelectField, TextField } from "@/ui/controls"
import { RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { isUpstream, namesOnly, type LimitRule } from "./applies"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, AmountField, DurationField, Form, IdField, MetricField, Notice, Rows, TimeField, useMetric, useSpan, type Row } from "./fields"
import {
  anyRequest, chargedCurrencies, concerns, currencies, editAccounting, freeId, fromNanos, idTaken, idWithin, isEditable, neverMatches, ownership, put, selectAll, startsWith, subjectOf,
  type ScopeMode, type Within,
} from "./model"
import { useText } from "./text"

// A limit is a constraint and the rule of the same ID that says when it counts.

interface Props { document: ConfigDocument; edit: Edit; within?: Within }
interface Limit { rule: LimitRule; constraint: Constraint }
/** The limit in the dialog, and the provider it stays within. */
export interface Editing extends Limit { isNew: boolean; provider?: Provider }

const CALLER_PARTS: Part[] = ["scope", "users", "keys", "public_models", "operations", "providers"]
const UPSTREAM_PARTS: Part[] = ["credentials", "providers", "upstream_models", "operations", "public_models"]
const PROVIDER_PARTS: Part[] = ["credentials", "upstream_models", "public_models", "operations"]
const UPSTREAM_SCOPES = QuotaScopeValues.filter(isUpstream)
const CALLER_SCOPES = QuotaScopeValues.filter((scope) => !isUpstream(scope))

const WITHIN_SCOPES: Record<ReturnType<typeof subjectOf>, QuotaScope[]> = { organization: ["organization", "member", "key"], user: ["user", "personal", "key"] }

const perMinute = (): ConstraintKind => ({ rate: { maximum: 60, seconds: 60 } })

export const newBudget = (document: ConfigDocument): ConstraintKind => ({ budget: {
  ...(unpriced(document)
    ? { measure: { quantity: "output_tokens" }, maximum: 1_000_000 }
    : { measure: { money: chargedCurrencies(document)[0] ?? currencies(document)[0] ?? "USD" }, maximum: 10_000_000_000 }),
  enforcement: "soft", window: { calendar: { month: Intl.DateTimeFormat().resolvedOptions().timeZone } },
} })

export function newLimit(document: ConfigDocument, side: LimitSide, provider?: Provider, within?: Within): Editing {
  return {
    isNew: true, provider,
    rule: {
      id: freeId(document, provider ? `${provider.id}-limit` : idWithin("limit", within)), disabled: false, then: side, ...ownership(within),
      when: { ...anyRequest(), ...startsWith(within), ...(provider && { providers: { ...selectAll(), ids: [provider.id] } }) },
    },
    constraint: { scope: side === "caller" ? (within ? subjectOf(within) : "user") : provider ? "provider" : "credential", kind: within ? newBudget(document) : perMinute() },
  }
}

/** Budgets in money count nothing without a price. */
const unpriced = ({ accounting: { rules } }: ConfigDocument) => rules.prices.every((rule) => rule.disabled || rule.then === "free")

/** Callers without the counted subject would be refused, so the rule must not match them. */
function scopesFor(scope: QuotaScope): ScopeMode[] | undefined {
  if (scope === "personal") return ["personal"]
  return scope === "organization" || scope === "member" ? ["only"] : undefined
}

const WINDOWS = ["day", "week", "month", "rolling", "first_use", "total", "fixed"] as const
export type WindowKind = (typeof WINDOWS)[number]
export function windowKind(window: BudgetWindow): WindowKind {
  if (!("calendar" in window)) return "rolling" in window ? "rolling" : "first_use"
  const { calendar } = window
  return typeof calendar === "string" ? "total" : "day" in calendar ? "day" : "week" in calendar ? "week" : "month" in calendar ? "month" : "fixed"
}
const zoneOf = (window: BudgetWindow): string =>
  "calendar" in window && typeof window.calendar === "object" && !("fixed" in window.calendar) ? Object.values(window.calendar)[0] as string : "UTC"

export function useLimitText() {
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

/** Rows with everything that can be done to a limit in place. */
export function useLimitRows({ document, edit, within: subject }: Props, open: (limit: Editing) => void, provider?: Provider) {
  const { say } = useText()
  const describe = useConditionText(document, provider, subject)
  const limitText = useLimitText()
  const { constraints } = document.accounting
  const setRules = (change: (rules: LimitRule[]) => LimitRule[]) =>
    editAccounting(edit, ({ rules }) => ({ rules: { ...rules, limits: change(rules.limits) } }))

  return (rule: LimitRule, within?: Provider): Row => {
    const constraint = constraints[rule.id]
    const budget = constraint && "budget" in constraint.kind ? constraint.kind.budget : null
    const currency = budget && "money" in budget.measure && budget.enforcement !== "notify" ? budget.measure.money : null
    const used = chargedCurrencies(document)
    return {
      id: rule.id,
      title: constraint ? limitText(constraint.kind) : say("limit_missing"),
      details: [
        [
          ...(constraint ? [within && isUpstream(constraint.scope)
            ? say(`share_${constraint.scope}`)
            : constraint.scope === "shared" ? say("counted_shared")
              : say("counted_text", { subject: say(`counted_${constraint.scope}`) })] : []),
          ...(budget ? [say(`enforcement_${budget.enforcement}`)] : []),
        ].join(" · "),
        describe.all(rule.when).join(" · ") || (within ? null : say("every_request")),
      ].filter(Boolean),
      notes: [
        ...(!constraint ? [say("limit_missing_body")] : []),
        ...(currency && unpriced(document) ? [say("budget_unpriced")]
          : currency && !used.includes(currency) ? [say("currency_unused", { list: used.join(", ") || "–" })] : []),
        ...(neverMatches(rule.when) ? [say("never_matches")] : []),
      ],
      disabled: rule.disabled,
      managedBy: subject?.own ? undefined : rule.managed_by,
      edit: !isEditable(rule, subject) || (constraint && !isKnown(constraint)) ? undefined : () => open({
        // Clearing another choice must not let the limit out of the provider.
        rule: within && !namesOnly(rule.when.providers, within.id) ? { ...rule, when: { ...rule.when, providers: { ...selectAll(), ids: [within.id] } } } : rule,
        constraint: constraint ?? { scope: rule.then === "caller" ? "user" : "credential", kind: perMinute() },
        isNew: false, provider: within,
      }),
      items: !isEditable(rule, subject) ? [] : [{
        icon: rule.disabled ? Power : PowerOff,
        label: say(rule.disabled ? "enable" : "disable"),
        onSelect: () => setRules((list) => put(list, { ...rule, disabled: !rule.disabled })),
      }],
      remove: !isEditable(rule, subject) ? undefined : {
        body: say("limit_delete"),
        run: () => editAccounting(edit, (accounting) => {
          const { [rule.id]: _, ...others } = accounting.constraints
          return { constraints: others, rules: { ...accounting.rules, limits: accounting.rules.limits.filter(({ id }) => id !== rule.id) } }
        }),
      },
    }
  }
}

/** Every limit, on callers and on what goes upstream, or those of one organization or user. */
export function AllLimits(props: Props) {
  const { say } = useText()
  const [editing, setEditing] = useState<Editing | null>(null)
  const row = useLimitRows(props, setEditing)
  const { document, within } = props
  return (
    <>
      {(["caller", "upstream"] as const).map((side) => {
        const rules = document.accounting.rules.limits.filter((rule) => rule.then === side && concerns(rule, within))
        const offered = !within || (within.own ? within.own.rules.includes(`${side}_limit`) : side === "caller")
        if (!offered && !rules.length) return null
        const name = within && side === "caller" ? subjectOf(within) : side
        return (
          <Section key={side} title={say(`limits_${name}`)}
            tools={offered && <AddButton onClick={() => setEditing(newLimit(document, side, undefined, within))}>{say("limit_add")}</AddButton>}>
            {rules.length ? <Rows label={say(`limits_${name}`)} rows={rules.map((rule) => row(rule))} /> : <p className="hint">{say(`limits_${name}_none`)}</p>}
          </Section>
        )
      })}
      {editing && <LimitForm {...props} {...editing} onClose={() => setEditing(null)} />}
    </>
  )
}

export function LimitForm({ document, edit, within, isNew, provider, notice, onClose, ...start }: Props & Editing & { notice?: string; onClose: () => void }) {
  const { say } = useText()
  const raw = useStore(advanced)
  const [{ rule, constraint }, setValue] = useState<Limit>(start)
  const { scope, kind } = constraint
  // A limit that lost its value or was mixed up by hand takes the side of what it counts.
  const side: LimitSide = isUpstream(scope) ? "upstream" : "caller"
  const known = chargedCurrencies(document)
  const setKind = (next: ConstraintKind) => setValue({ rule, constraint: { ...constraint, kind: next } })
  const setScope = (next: QuotaScope) => {
    const { when } = rule
    const fixed = scopesFor(next)?.[0]
    const account = side === "upstream" ? when.scope
      : fixed === "personal" ? "personal" : fixed === "only" ? (typeof when.scope !== "string" && "only" in when.scope ? when.scope : { only: [] })
        : when.scope === "personal" ? "any" : when.scope
    setValue({ constraint: { ...constraint, scope: next }, rule: { ...rule, when: { ...when, scope: account } } })
  }
  const problem = neverMatches(rule.when) ? say("choose_missing") : undefined
  return (
    <Form title={say(isNew ? "limit_add" : "limit_edit")} onClose={onClose} problem={problem}
      onSave={() => editAccounting(edit, (accounting) => ({
        constraints: { ...accounting.constraints, [rule.id]: constraint },
        rules: { ...accounting.rules, limits: put(accounting.rules.limits, { ...rule, then: side }) },
      }))}>
      {notice && <Notice>{notice}</Notice>}
      <RadioEntries label={say("limit_kind")} value={"rate" in kind ? "rate" : "concurrent" in kind ? "concurrent" : "budget"}
        options={(["rate", "concurrent", "budget"] as const).map((value) => ({ value, label: say(`kind_${value}`), hint: say(`kind_${value}_hint`) }))}
        onChange={(next) => setKind(next === "rate" ? perMinute() : next === "concurrent" ? { concurrent: { maximum: 5, ttl_secs: 60 } } : newBudget(document))} />
      {"rate" in kind && <div className="form-grid">
        <NumberField required min={1} label={say("requests")} value={kind.rate.maximum || null} onChange={(maximum) => setKind({ rate: { ...kind.rate, maximum: maximum ?? 0 } })} />
        <DurationField label={say("within")} value={kind.rate.seconds} onChange={(seconds) => setKind({ rate: { ...kind.rate, seconds } })} />
      </div>}
      {"concurrent" in kind && <div className="form-grid">
        <NumberField required min={1} max={4_294_967_295} label={say("at_once")} value={kind.concurrent.maximum || null}
          onChange={(maximum) => setKind({ concurrent: { ...kind.concurrent, maximum: maximum ?? 0 } })} />
        <DurationField label={say("lease")} hint={say("lease_hint")} value={kind.concurrent.ttl_secs} onChange={(ttl_secs) => setKind({ concurrent: { ...kind.concurrent, ttl_secs } })} />
      </div>}
      {"budget" in kind && <BudgetFields value={kind.budget} currencies={known} unpriced={unpriced(document)} onChange={(budget) => setKind({ budget })} />}
      {provider
        ? <RadioEntries label={say("share")} value={scope} onChange={(next) => setScope(next as QuotaScope)}
            options={UPSTREAM_SCOPES.map((value) => ({ value, label: say(`share_${value}`), hint: say(`counted_${value}_hint`) }))} />
        : <SelectField label={say("share")} hint={say(within && scope === "organization" ? "counted_shared_hint" : within && scope === "member" ? "counted_member_hint_organization" : `counted_${scope}_hint`)} value={scope} onChange={(next) => setScope(next as QuotaScope)}
            options={(side === "upstream" ? UPSTREAM_SCOPES : within ? [...new Set([...WITHIN_SCOPES[subjectOf(within)], scope])] : CALLER_SCOPES).map((value) => ({ value, label: say(`counted_${value}`) }))} />}
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} provider={provider} within={within} value={rule.when} onChange={(when) => setValue({ constraint, rule: { ...rule, when } })} scopes={scopesFor(scope)}
        parts={provider ? PROVIDER_PARTS : side === "upstream" ? UPSTREAM_PARTS : scope === "personal" ? CALLER_PARTS.slice(1) : CALLER_PARTS} />
      {(!provider || raw) && <IdField value={rule.id} isNew={isNew} taken={idTaken(document, rule.id)} onChange={(id) => setValue({ constraint, rule: { ...rule, id } })} />}
    </Form>
  )
}

type Budget = Extract<ConstraintKind, { budget: unknown }>["budget"]

function BudgetFields({ value, currencies: known, unpriced, onChange }: {
  value: Budget
  currencies: string[]
  unpriced: boolean
  onChange: (value: Budget) => void
}) {
  const { say } = useText()
  const { measure, window } = value
  const set = (next: Partial<Budget>) => onChange({ ...value, ...next })
  const setMeasure = (next: Measure, maximum = value.maximum) => set({ measure: next, maximum })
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
      {unused && <Notice>{unpriced ? say("budget_unpriced") : say("currency_unused", { list: known.join(", ") || "–" })}</Notice>}
      <WindowFields value={window} onChange={(next) => set({ window: next })} />
      <RadioEntries label={say("enforcement")} value={value.enforcement} onChange={(next) => set({ enforcement: next as Budget["enforcement"] })}
        options={EnforcementValues.map((mode) => ({ value: mode, label: say(`enforcement_${mode}`), hint: say(`enforcement_${mode}_hint`) }))} />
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
