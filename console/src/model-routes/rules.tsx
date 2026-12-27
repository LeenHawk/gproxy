import { ArrowDown, ArrowUp, Copy, Plus, Power, PowerOff, Trash2 } from "lucide-react"
import { useState } from "react"
import type { ConfigDocument, SchedulingRule } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { move } from "@/policies/model"
import { Button } from "@/ui/controls"
import { Panel } from "@/ui/provider-parts"
import { toast } from "@/ui/toast"
import { useNames } from "./names"
import { RuleRow } from "./rule-row"

const insert = <T,>(list: T[], at: number, item: T) => [...list.slice(0, at), item, ...list.slice(at)]

/** Which requests do not follow the default policy. */
export function RoutingRules({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const names = useNames(document)
  const { text } = names
  // An empty rule would cover all requests, so a new one is stored with its first choice.
  const [adding, setAdding] = useState<number | null>(null)
  // Rows are told apart by position, which a new row changes.
  const [round, setRound] = useState(0)
  const { rules } = document.scheduling
  const change = (to: (rules: SchedulingRule[]) => SchedulingRule[]) => edit((current) => ({ ...current, scheduling: { ...current.scheduling, rules: to(current.scheduling.rules) } }))
  const covered = rules.findIndex((rule) => !rule.disabled && !rule.when)
  const rows = adding === null ? rules : insert(rules, adding, { name: "", providers: {}, credentials: {} })
  const shadowed = rows.findIndex((rule, index) => index !== adding && !rule.disabled && !rule.when)

  const remove = (index: number, rule: SchedulingRule) => {
    change((list) => list.filter((_, i) => i !== index))
    toast(text("rule_deleted"), "clear", { label: text("undo"), run: () => change((list) => insert(list, index, rule)) })
  }
  return (
    <Panel className="mt-10" title={text("rules")} count={rules.length || undefined}
      tools={<Button disabled={adding !== null} onClick={() => { setAdding(covered < 0 ? rules.length : covered); setRound(round + 1) }}><Plus aria-hidden data-icon="inline-start" />{text("rule_add")}</Button>}>
      {!!rows.length && <ol className="border-t border-border">
        {rows.map((rule, index) => {
          const isNew = index === adding
          const stored = adding !== null && index > adding ? index - 1 : index
          const replace = (next: SchedulingRule) => change((list) => list.map((item, i) => (i === stored ? next : item)))
          return <RuleRow key={`${round}:${index}`} names={names} rule={rule} number={index + 1} isNew={isNew} defaults={document.scheduling}
            unreachable={shadowed >= 0 && index > shadowed && !rule.disabled}
            onChange={(next) => {
              if (!isNew) return replace(next)
              change((list) => insert(list, index, next))
              setAdding(null)
            }}
            menu={isNew ? [{ icon: Trash2, label: text("rule_delete"), danger: true, onSelect: () => setAdding(null) }] : [
              { icon: ArrowUp, label: text("move_up"), disabled: !index || adding !== null, onSelect: () => change((list) => move(list, index, -1)) },
              { icon: ArrowDown, label: text("move_down"), disabled: index === rows.length - 1 || adding !== null, onSelect: () => change((list) => move(list, index, 1)) },
              { icon: Copy, label: text("duplicate"), disabled: adding !== null, onSelect: () => change((list) => insert(list, index + 1, rule)) },
              { icon: rule.disabled ? Power : PowerOff, label: text(rule.disabled ? "enable" : "disable"), onSelect: () => {
                const { disabled, ...rest } = rule
                replace(disabled ? rest : { ...rest, disabled: true })
              } },
              { icon: Trash2, label: text("rule_delete"), danger: true, disabled: adding !== null, onSelect: () => remove(index, rule) },
            ]} />
        })}
      </ol>}
    </Panel>
  )
}
