import { ArrowDown, ArrowUp, Power, PowerOff } from "lucide-react"
import { useState } from "react"
import type { Condition, ConfigDocument, OrganizationChoices } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Section } from "@/ui/page"
import { ConditionFields, useConditionText } from "./condition"
import { AddButton, Form, IdField, Picks, Rows, type Row } from "./fields"
import { anyRequest, freeId, idTaken, idWithin, move, neverMatches, ownership, put, startsWith, type Within } from "./model"
import { useText } from "./text"

// Which of the offered rewrites an organization uses, and when.

interface Rule { id: string; disabled: boolean; when: Condition; then: string[]; managed_by?: string }
interface Props { document: ConfigDocument; edit: Edit; within: Within & { own: OrganizationChoices } }

export function Selections({ document, edit, within }: Props) {
  const { say } = useText()
  const describe = useConditionText(document, undefined, within)
  const [editing, setEditing] = useState<{ rule: Rule; isNew: boolean } | null>(null)
  const list: Rule[] = document.accounting.rules.rewrites
  const change = (to: (rules: Rule[]) => Rule[]) => edit((current) => {
    const { accounting } = current
    return { ...current, accounting: { ...accounting, rules: { ...accounting.rules, rewrites: to(accounting.rules.rewrites) } } }
  })
  const offered = within.own.rewrites
  const rows = list.map((rule, index): Row => ({
    id: rule.id,
    title: rule.then.join(" → "),
    details: [describe.all(rule.when).join(" · ") || say("every_request")],
    notes: neverMatches(rule.when) ? [say("never_matches")] : [],
    disabled: rule.disabled,
    edit: () => setEditing({ rule, isNew: false }),
    items: [
      { icon: ArrowUp, label: say("up"), disabled: index === 0, onSelect: () => change((rules) => move(rules, index, -1)) },
      { icon: ArrowDown, label: say("down"), disabled: index === list.length - 1, onSelect: () => change((rules) => move(rules, index, 1)) },
      { icon: rule.disabled ? Power : PowerOff, label: say(rule.disabled ? "enable" : "disable"), onSelect: () => change((rules) => put(rules, { ...rule, disabled: !rule.disabled })) },
    ],
    remove: { body: say("selection_delete"), run: () => change((rules) => rules.filter(({ id }) => id !== rule.id)) },
  }))
  return (
    <Section title={say("own_rewrites")} tools={offered.length > 0 && <AddButton onClick={() => setEditing({ isNew: true, rule: {
      id: freeId(document, idWithin("rewrites", within)), disabled: false, when: { ...anyRequest(), ...startsWith(within) }, ...ownership(within),
      then: [],
    } })}>{say("price_rule_add")}</AddButton>}>
      {rows.length ? <Rows numbered label={say("own_rewrites")} rows={rows} /> : <p className="hint">{say(offered.length ? "own_none" : "own_no_offers")}</p>}
      {editing && <SelectionForm {...editing} document={document} within={within} onClose={() => setEditing(null)}
        onSave={(rule) => change((rules) => put(rules, rule))} />}
    </Section>
  )
}

function SelectionForm({ document, within, rule, isNew, onClose, onSave }: Omit<Props, "edit"> & {
  rule: Rule
  isNew: boolean
  onClose: () => void
  onSave: (rule: Rule) => void
}) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const { then } = value
  const options = [...new Set([...within.own.rewrites, ...then])].map((name) => ({ value: name, label: name }))
  return (
    <Form title={say(isNew ? "price_rule_add" : "price_rule_edit")} onClose={onClose} onSave={() => onSave(value)}
      problem={!then.length || neverMatches(value.when) ? say("choose_missing") : undefined}>
      <Picks label={say("own_rewrites")} hint={say("apply_order")} error={then.length ? undefined : say("choose_one")} value={then} options={options}
        onChange={(next) => setValue({ ...value, then: next })} />
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} within={within} value={value.when} onChange={(when) => setValue({ ...value, when })} parts={["users", "keys", "public_models", "operations"]} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}
