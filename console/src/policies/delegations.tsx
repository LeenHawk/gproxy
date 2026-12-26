import { useState } from "react"
import type { ConfigDocument, Delegation, ManagementAction, Offers, RuleKind } from "@/api/types"
import { spoken } from "@/lib/label"
import type { Edit } from "@/lib/draft"
import { SelectField } from "@/ui/controls"
import { Section } from "@/ui/page"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, Form, IdField, Picks, Rows, type Row } from "./fields"
import { anyRequest, freeId, idTaken, isOnly, neverMatches, put, selectAll, selectorMode, type Within } from "./model"
import { ORGANIZATION_ACTIONS } from "./permissions"
import { useText } from "./text"

// What the administrators of an organization maintain themselves.

const KINDS: RuleKind[] = ["permission", "caller_limit", "upstream_limit", "rewrite", "strategy"]
const ACTION: Record<RuleKind, ManagementAction> = {
  permission: "manage_permissions", caller_limit: "manage_limits", upstream_limit: "manage_limits", rewrite: "manage_rewrites", strategy: "manage_strategies",
  price: "manage_prices",
}
const noOffers = (): Offers => ({ before_strategy: null, before_rewrite: null, strategies: [], rewrites: [] })

type Rules = ConfigDocument["accounting"]["rules"]

/** A delegation counts only for those who also hold the right to edit such rules. */
function grant(document: ConfigDocument, id: string): Rules["management"] {
  const { delegations, management } = document.accounting.rules
  const own = delegations.filter((item) => item.organization === id)
  const needed = new Set([...own.flatMap(({ rules }) => rules.map((kind) => ACTION[kind])),
    ...own.flatMap((item): ManagementAction[] => (item.management.length ? ["manage_permissions"] : []))])
  const covers = (rule: Rules["management"][number]) => {
    const { when, then, disabled, managed_by } = rule
    const scope = when.scope === "any" || (typeof when.scope === "object" && "only" in when.scope && when.scope.only.includes(id))
    return !disabled && !managed_by && then.effect === "allow" && scope && !when.ids && selectorMode(when.users) === "all"
      && (when.resources === "organization" || when.resources === "all")
  }
  const usable = management.filter(covers)
  const missing = [...needed].filter((action) => !usable.some(({ when }) => when.actions.includes(action)))
  if (!missing.length) return management
  const local = usable.find(({ when }) => isOnly(when.scope, id))
  return local
    ? put(management, { ...local, when: { ...local.when, actions: [...local.when.actions, ...missing] } })
    : [...management, {
        id: freeId(document, `${id}-manage`), disabled: false, then: { effect: "allow", priority: 0 },
        when: { scope: { only: [id] }, users: selectAll(), actions: missing, resources: "organization" },
      }]
}

/** Rules of the organization cannot stay once their kind is withdrawn. */
function withdraw({ accounting }: ConfigDocument, id: string): ConfigDocument["accounting"] {
  const { rules, constraints } = accounting
  const own = rules.delegations.filter((item) => item.organization === id)
  const keeps = (kind: RuleKind) => own.some((item) => item.rules.includes(kind))
  const left = <T extends { managed_by?: string }>(list: T[], keep: (rule: T) => boolean) => list.filter((rule) => rule.managed_by !== id || keep(rule))
  const limits = left(rules.limits, ({ then }) => keeps(`${then}_limit`))
  const dropped = new Set(rules.limits.filter((rule) => !limits.includes(rule)).map((rule) => rule.id))
  return {
    ...accounting,
    constraints: Object.fromEntries(Object.entries(constraints).filter(([name]) => !dropped.has(name))),
    rules: {
      ...rules, limits,
      permissions: left(rules.permissions, () => keeps("permission")),
      strategies: left(rules.strategies, () => keeps("strategy")),
      rewrites: left(rules.rewrites, () => keeps("rewrite")),
      management: left(rules.management, () => own.some((item) => item.management.length > 0)),
    },
  }
}

function change(document: ConfigDocument, id: string, to: (list: Delegation[]) => Delegation[], offers?: Offers): ConfigDocument {
  const { accounting } = document
  const delegations = to(accounting.rules.delegations)
  const own = delegations.filter((item) => item.organization === id)
  const offered = offers ?? document.offers[id] ?? noOffers()
  const chosen: Offers = {
    ...(own.some((item) => item.rules.includes("rewrite")) ? offered : { ...offered, rewrites: [], before_rewrite: null }),
    ...(own.some((item) => item.rules.includes("strategy")) ? {} : { strategies: [], before_strategy: null }),
  }
  const { [id]: _, ...others } = document.offers
  const next = {
    ...document, accounting: { ...accounting, rules: { ...accounting.rules, delegations } },
    offers: chosen.rewrites.length || chosen.strategies.length ? { ...others, [id]: chosen } : others,
  }
  const kept = { ...next, accounting: withdraw(next, id) }
  return { ...kept, accounting: { ...kept.accounting, rules: { ...kept.accounting.rules, management: grant(kept, id) } } }
}

interface Props { document: ConfigDocument; edit: Edit; within: Within }

export function Delegations({ document, edit, within }: Props) {
  const { say, word } = useText()
  const describe = useConditionText(document, undefined, within)
  const [editing, setEditing] = useState<{ item: Delegation; isNew: boolean } | null>(null)
  const { id } = within
  const rows = document.accounting.rules.delegations.filter((item) => item.organization === id).map((item): Row => ({
    id: item.id,
    title: item.rules.map((kind) => say(`kind_of_${kind}`)).join(", ") || say("management"),
    details: [
      ...(item.management.length ? [say("delegation_rights", { list: item.management.map((name) => word(`action_${name}`, spoken(name))).join(", ") })] : []),
      describe.all(item.when).join(" · ") || say("every_request"),
    ],
    notes: neverMatches(item.when) ? [say("never_matches")] : [],
    edit: () => setEditing({ item, isNew: false }),
    items: [],
    remove: {
      body: say("delegation_delete"),
      run: () => edit((current) => change(current, id, (list) => list.filter((other) => other.id !== item.id))),
    },
  }))
  return (
    <Section title={say("delegation")} note={say("delegation_note")} tools={<AddButton onClick={() => setEditing({
      isNew: true, item: { id: freeId(document, `${id}-delegation`), organization: id, rules: ["caller_limit", "permission"], when: anyRequest(), management: [] },
    })}>{say("delegation_add")}</AddButton>}>
      {rows.length ? <Rows label={say("delegation")} rows={rows} /> : <p className="hint">{say("delegation_none")}</p>}
      {editing && <DelegationForm {...editing} document={document} edit={edit} within={within} onClose={() => setEditing(null)} />}
    </Section>
  )
}

function DelegationForm({ document, edit, within, item, isNew, onClose }: Props & { item: Delegation; isNew: boolean; onClose: () => void }) {
  const { say, word } = useText()
  const [value, setValue] = useState(item)
  const [offers, setOffers] = useState(() => document.offers[within.id] ?? noOffers())
  const { rules, when } = value
  const has = (kind: RuleKind) => rules.includes(kind)
  const setKinds = (next: RuleKind[]) => {
    // Limits, access rules and scheduling each know only a part of a request.
    const { keys: _, credentials: __, ...known } = when
    setValue({ ...value, rules: next, when: {
      ...known, ...(when.keys && !next.includes("permission") && { keys: when.keys }),
      ...(next.includes("strategy") && { providers: selectAll() }),
      ...((next.includes("strategy") || next.includes("caller_limit")) && { upstream_models: selectAll() }),
    } })
  }
  const parts: Part[] = ["users", "public_models", "operations", ...(has("strategy") ? [] : ["providers" as const])]
  const problem = !rules.length && !value.management.length ? say("delegation_empty") : neverMatches(when) ? say("choose_missing")
    : (has("rewrite") && !offers.rewrites.length) || (has("strategy") && !offers.strategies.length) ? say("offers_missing") : undefined
  const place = (name: "before_rewrite" | "before_strategy", list: { id: string; managed_by?: string }[]) => (
    <SelectField label={say("offer_place")} hint={say("offer_place_hint")} value={offers[name] ?? ""}
      options={[{ value: "", label: say("offer_last") }, ...list.filter((rule) => !rule.managed_by).map((rule) => ({ value: rule.id, label: say("offer_before", { id: rule.id }) }))]}
      onChange={(next) => setOffers({ ...offers, [name]: next || null })} />
  )
  return (
    <Form title={say(isNew ? "delegation_add" : "delegation_edit")} onClose={onClose} problem={problem}
      onSave={() => edit((current) => change(current, within.id, (list) => put(list, value), offers))}>
      <Picks label={say("delegation_kinds")} value={rules} onChange={(next) => setKinds(next as RuleKind[])}
        options={KINDS.map((kind) => ({ value: kind, label: say(`kind_of_${kind}`) }))} />
      {has("rewrite") && <div className="form-grid">
        <Picks label={say("offer_rewrites")} error={offers.rewrites.length ? undefined : say("choose_one")} value={offers.rewrites}
          options={document.rewrites.map(({ name }) => ({ value: name, label: name }))} onChange={(rewrites) => setOffers({ ...offers, rewrites })} />
        {place("before_rewrite", document.accounting.rules.rewrites)}
      </div>}
      {has("strategy") && <div className="form-grid">
        <Picks label={say("offer_strategies")} error={offers.strategies.length ? undefined : say("choose_one")} value={offers.strategies}
          options={Object.keys(document.strategies).map((name) => ({ value: name, label: name }))} onChange={(strategies) => setOffers({ ...offers, strategies })} />
        {place("before_strategy", document.accounting.rules.strategies)}
      </div>}
      <Picks label={say("delegation_actions")} hint={say("delegation_actions_hint")} value={value.management}
        options={[...new Set([...ORGANIZATION_ACTIONS, ...value.management])].map((name) => ({ value: name, label: word(`action_${name}`, spoken(name)) }))}
        onChange={(management) => setValue({ ...value, management: management as ManagementAction[] })} />
      <h3>{say("delegation_when")}</h3>
      <ConditionFields document={document} within={within} value={when} onChange={(next) => setValue({ ...value, when: next })} parts={parts} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(next) => setValue({ ...value, id: next })} />
    </Form>
  )
}
