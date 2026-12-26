import { useState } from "react"
import type { Ceiling, Condition, ConfigDocument, ManagementAction } from "@/api/types"
import { ManagementActionValues } from "@/api/generated"
import type { Edit } from "@/lib/draft"
import { spoken } from "@/lib/label"
import { RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { ConditionFields, useConditionText } from "./condition"
import { AddButton, Form, IdField, Notice, Picks, Rows, type Row } from "./fields"
import { anyRequest, editAccounting, neverMatches } from "./model"
import { useText } from "./text"

interface Props { document: ConfigDocument; edit: Edit }

const editCeilings = (edit: Edit, change: (ceilings: Record<string, Ceiling>) => Record<string, Ceiling>) =>
  editAccounting(edit, ({ rules }) => ({ rules: { ...rules, ceilings: change(rules.ceilings) } }))

/** No operation at all: such a key is only for the management API. */
const refusesCalls = ({ operations }: Condition) => operations?.length === 0

export function KeyRestrictions({ document, edit }: Props) {
  const { say, word } = useText()
  const describe = useConditionText(document)
  const [editing, setEditing] = useState<{ id: string | null; ceiling: Ceiling } | null>(null)
  const calls = (when: Condition) =>
    refusesCalls(when) ? say("ceiling_calls_none") : describe.all(when).join(" · ") || say("ceiling_calls_all")
  const rights = (actions: ManagementAction[]) => actions.length
    ? say("ceiling_rights", {
        list: actions.length === ManagementActionValues.length ? say("every_action") : actions.map((name) => word(`action_${name}`, spoken(name))).join(", "),
      })
    : say("ceiling_rights_none")
  const rows = Object.entries(document.accounting.rules.ceilings).map(([id, ceiling]): Row => ({
    id,
    title: id,
    details: [calls(ceiling.when), rights(ceiling.management)],
    notes: !refusesCalls(ceiling.when) && neverMatches(ceiling.when) ? [say("ceiling_never")] : [],
    edit: () => setEditing({ id, ceiling }),
    items: [],
    remove: {
      body: say("ceiling_delete"),
      run: () => editCeilings(edit, ({ [id]: _, ...others }) => others),
    },
  }))
  return (
    <Section title={say("ceilings")} note={say("ceilings_note")} tools={
      <AddButton onClick={() => setEditing({ id: null, ceiling: { when: anyRequest(), management: [] } })}>{say("ceiling_add")}</AddButton>
    }>
      {rows.length ? <Rows label={say("ceilings")} rows={rows} /> : <p className="hint">{say("ceilings_none")}</p>}
      {editing && <CeilingForm {...editing} document={document} edit={edit} onClose={() => setEditing(null)} />}
    </Section>
  )
}

function CeilingForm({ document, edit, id, ceiling, onClose }: Props & { id: string | null; ceiling: Ceiling; onClose: () => void }) {
  const { say, word } = useText()
  const [name, setName] = useState(id ?? "")
  const [calls, setCalls] = useState(!refusesCalls(ceiling.when))
  const [when, setWhen] = useState<Condition>(() => {
    const { operations, ...others } = ceiling.when
    return operations?.length ? ceiling.when : others
  })
  const [management, setManagement] = useState(ceiling.management)
  const problem = calls ? (neverMatches(when) ? say("restriction_missing") : undefined)
    : management.length ? undefined : say("ceiling_nothing")
  return (
    <Form title={id === null ? say("ceiling_add") : say("ceiling_edit", { id })} onClose={onClose} problem={problem}
      onSave={() => editCeilings(edit, (ceilings) => ({
        ...ceilings, [name]: { when: calls ? when : { ...when, operations: [] }, management },
      }))}>
      {id === null
        ? <IdField isNew value={name} hint={say("ceiling_id_hint")} taken={Object.hasOwn(document.accounting.rules.ceilings, name)}
            onChange={(next) => setName(next.trim())} />
        : <Notice>{say("ceiling_shared")}</Notice>}
      <RadioEntries label={say("ceiling_calls")} value={calls ? "some" : "none"} onChange={(next) => setCalls(next === "some")}
        options={[{ value: "some", label: say("ceiling_calls_some") }, { value: "none", label: say("ceiling_calls_none") }]} />
      {calls && <ConditionFields access document={document} tools={[]} value={when} onChange={setWhen}
        parts={["public_models", "operations", "providers", "upstream_models", "credentials"]} />}
      {calls && !!when.operations?.length && !when.operations.includes("list_models") && <Notice tone="idle">{say("ceiling_no_list")}</Notice>}
      <Picks label={say("management")} hint={say("ceiling_rights_hint")} value={management}
        options={ManagementActionValues.map((action) => ({ value: action, label: word(`action_${action}`, spoken(action)) }))}
        onChange={(actions) => setManagement(actions as ManagementAction[])} />
    </Form>
  )
}
