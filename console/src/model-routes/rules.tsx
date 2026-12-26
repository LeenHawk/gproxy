import { ArrowDown, ArrowUp, Pencil, Trash2 } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, SchedulingRule } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { move } from "@/policies/model"
import { IconButton, Link, Menu } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Panel } from "@/ui/provider-parts"
import { Status } from "@/ui/status"
import { formatTerms, measureOrder } from "./expression"
import { RuleForm } from "./rule-form"
import { Sentence, useNames } from "./sentence"

const blank = (): SchedulingRule => ({ name: "", providers: {}, credentials: {} })

/** Which requests are not served in the usual order. */
export function RoutingRules({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { text } = useNames(document)
  const [editing, setEditing] = useState<{ index: number; rule: SchedulingRule; asks?: boolean } | null>(null)
  const [removing, setRemoving] = useState<number | null>(null)
  const { rules, on_failure } = document.scheduling
  const change = (to: (rules: SchedulingRule[]) => SchedulingRule[]) => edit((current) => ({ ...current, scheduling: { ...current.scheduling, rules: to(current.scheduling.rules) } }))
  const add = (rule: SchedulingRule, asks?: boolean) => setEditing({ index: rules.length, rule, asks })
  const covered = rules.findIndex((rule) => !rule.disabled && !rule.when)
  const removed = removing === null ? undefined : rules[removing]
  return (
    <Panel className="mt-10" title={text("rules")} count={rules.length || undefined} tools={<Menu named label={text("rule_add")} items={[
      { label: text("template_people"), onSelect: () => add(blank(), true) },
      { label: text("template_stream"), onSelect: () => add({ ...blank(), when: formatTerms([{ subject: "streaming", not: false, values: [] }]), providers: { order: [measureOrder("provider", "first_token")] } }) },
      { label: text("template_quota"), onSelect: () => add({ ...blank(), credentials: { order: [measureOrder("credential", "quota")] } }) },
      { label: text("template_blank"), onSelect: () => add(blank()) },
    ]} />}>
      {rules.length > 1 && <p className="mb-2 text-muted-foreground">{text("rules_order")}</p>}
      <ol className="border-y border-border">
        {rules.map((rule, index) => (
          <li key={index} className="grid grid-cols-[1.5rem_minmax(0,1fr)] items-start gap-x-3 gap-y-1 border-b border-border py-3 sm:grid-cols-[1.5rem_minmax(0,1fr)_auto]">
            <span className="text-muted-foreground tabular-nums sm:pt-1.5">{index + 1}</span>
            <div className={rule.disabled ? "grid gap-1 opacity-60 sm:pt-1.5" : "grid gap-1 sm:pt-1.5"}>
              {(rule.name || rule.disabled) && <h3>{rule.name} {rule.disabled && <Status tone="idle">{text("disabled")}</Status>}</h3>}
              <Sentence document={document} rule={rule} />
              {covered >= 0 && index > covered && !rule.disabled && <Status tone="caution">{text("unreachable")}</Status>}
            </div>
            <div className="flex max-sm:col-start-2">
              <IconButton icon={ArrowUp} label={text("move_up")} disabled={!index} onClick={() => change((list) => move(list, index, -1))} />
              <IconButton icon={ArrowDown} label={text("move_down")} disabled={index === rules.length - 1} onClick={() => change((list) => move(list, index, 1))} />
              <IconButton icon={Pencil} label={text("rule_edit")} onClick={() => setEditing({ index, rule })} />
              <IconButton icon={Trash2} label={text("rule_delete")} onClick={() => setRemoving(index)} />
              <Menu label={text("rule_more")} items={[{ label: text(rule.disabled ? "enable" : "disable"), onSelect: () => change((list) => list.map((item, i) => (i === index ? { ...item, disabled: !item.disabled } : item))) }]} />
            </div>
          </li>
        ))}
        {covered < 0 && <li className="py-3 text-muted-foreground">
          {text(rules.length ? "otherwise" : "otherwise_all")} {t("scheduling.on_failure")}{": "}
          <Link to="/configuration/settings">{t(`scheduling.failure_${on_failure}`)}</Link>
        </li>}
      </ol>
      {editing && <RuleForm document={document} rule={editing.rule} isNew={editing.index === rules.length} asks={editing.asks} onClose={() => setEditing(null)}
        onSave={(rule) => change((list) => (editing.index < list.length ? list.map((item, i) => (i === editing.index ? rule : item))
          // Behind a rule for all requests it would never apply.
          : rule.when && covered >= 0 ? [...list.slice(0, covered), rule, ...list.slice(covered)] : [...list, rule]))} />}
      {removed && <Confirm danger title={text("rule_delete")} action={text("rule_delete")} onClose={() => setRemoving(null)}
        run={async () => change((list) => list.filter((_, i) => i !== removing))}>
        <Sentence document={document} rule={removed} />
        <p>{text("rule_delete_body")}</p>
      </Confirm>}
    </Panel>
  )
}
