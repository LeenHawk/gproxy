import { useState } from "react"
import type { Audience, ConfigDocument, Visibility } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { SelectField, type Option } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { SearchBox } from "@/ui/provider-parts"
import { ScopeField, useConditionText, UsersField } from "./condition"
import { AddButton, Form, Notice, Picks, Rows, type Row } from "./fields"
import { editAccounting, nothingSelected, publicModels, scopeEmpty, selectAll, selectorMode } from "./model"
import { useText } from "./text"

const KINDS = ["public_models", "providers", "credentials"] as const
type Kind = (typeof KINDS)[number]
interface Props { document: ConfigDocument; edit: Edit }
export interface Entry { kind: Kind; id: string; name: string; audience: Audience }

/** Long lists, such as one entry for each imported credential, get a search field. */
const SEARCHED = 8

export const editVisibility = (edit: Edit, kind: Kind, change: (audiences: Visibility[Kind]) => Visibility[Kind]) =>
  editAccounting(edit, ({ rules }) => ({ rules: { ...rules, visibility: { ...rules.visibility, [kind]: change(rules.visibility[kind]) } } }))

function objects(document: ConfigDocument, kind: Kind): Option[] {
  switch (kind) {
    case "public_models": return publicModels(document).map((id) => ({ value: id, label: id }))
    case "providers": return [...document.providers, ...document.mcp_servers].map(({ id, name }) => ({ value: id, label: name || id }))
    case "credentials": return [...document.providers, ...document.mcp_servers].flatMap(({ id, name, credentials }) =>
      credentials.map((credential: { id: string }) => ({ value: credential.id, label: `${name || id}: ${credential.id}` })))
  }
}

const hidden = ({ scope, users }: Audience) => scopeEmpty(scope) || nothingSelected(users)
const unrestricted = ({ scope, users }: Audience) => scope === "any" && selectorMode(users) === "all"

export function RestrictedObjects({ document, edit }: Props) {
  const { say } = useText()
  const describe = useConditionText(document)
  const [query, setQuery] = useState("")
  const [editing, setEditing] = useState<Entry | "new" | null>(null)
  const [lifting, setLifting] = useState<Entry | null>(null)
  const { visibility } = document.accounting.rules
  const needle = query.trim().toLowerCase()
  const total = KINDS.reduce((sum, kind) => sum + Object.keys(visibility[kind]).length, 0)
  const lists = KINDS.map((kind) => {
    const names = new Map(objects(document, kind).map(({ value, label }) => [value, label]))
    const rows = Object.entries(visibility[kind]).flatMap(([id, audience]): Row[] => {
      const name = names.get(id)
      if (needle && !`${name ?? ""}\n${id}`.toLowerCase().includes(needle)) return []
      const entry = { kind, id, name: name ?? id, audience }
      const audienceText = [...describe.scope(audience.scope), ...describe.users(audience.users)].join(" · ")
      return [{
        id,
        title: entry.name,
        details: hidden(audience) || !audienceText ? [] : [audienceText],
        notes: [
          ...(name === undefined ? [say("visibility_unknown")] : []),
          ...(hidden(audience) ? [say("visibility_nobody")] : unrestricted(audience) ? [say("visibility_open")] : []),
        ],
        edit: () => setEditing(entry),
        items: [{ label: say("visibility_lift"), danger: true, onSelect: () => setLifting(entry) }],
      }]
    })
    return { kind, rows }
  }).filter(({ rows }) => rows.length)
  return (
    <Section title={say("visibility")} note={say("visibility_note")} tools={
      <AddButton onClick={() => setEditing("new")}>{say("visibility_add")}</AddButton>
    }>
      {(total > SEARCHED || query) && <SearchBox className="mb-2 max-w-sm" label={say("visibility_find")} value={query} onChange={setQuery} />}
      {!lists.length && <p className="hint">{say(total ? "found_none" : "visibility_none")}</p>}
      {lists.map(({ kind, rows }) => (
        <div key={kind} className="policy-sub">
          <header><h3>{say(`part_${kind}`)}</h3></header>
          <Rows label={say(`part_${kind}`)} rows={rows} />
        </div>
      ))}
      {editing && <AudienceForm entry={editing === "new" ? undefined : editing} document={document} edit={edit} onClose={() => setEditing(null)} />}
      {lifting && <Confirm danger title={say("visibility_lift_title", { name: lifting.name })} action={say("visibility_lift")} onClose={() => setLifting(null)}
        run={() => Promise.resolve(editVisibility(edit, lifting.kind, ({ [lifting.id]: _, ...others }) => others))}>
        <p>{say("visibility_lift_body")}</p>
        <p>{say("draft_note")}</p>
      </Confirm>}
    </Section>
  )
}

export function AudienceForm({ document, edit, entry, onClose }: Props & { entry?: Entry; onClose: () => void }) {
  const { say } = useText()
  const [kind, setKind] = useState<Kind>(entry?.kind ?? "public_models")
  const [ids, setIds] = useState<string[]>(entry ? [entry.id] : [])
  const [audience, setAudience] = useState<Audience>(entry?.audience ?? { scope: "any", users: selectAll() })
  const restricted = document.accounting.rules.visibility[kind]
  const problem = !ids.length || hidden(audience) ? say("restriction_missing") : unrestricted(audience) ? say("visibility_everyone") : undefined
  return (
    <Form title={entry ? say("visibility_edit", { name: entry.name }) : say("visibility_add")} onClose={onClose} problem={problem}
      onSave={() => editVisibility(edit, kind, (audiences) => ({ ...audiences, ...Object.fromEntries(ids.map((id) => [id, audience])) }))}>
      {!entry && <div className="form-grid">
        <SelectField label={say("visibility_kind")} value={kind} options={KINDS.map((item) => ({ value: item, label: say(`part_${item}`) }))}
          onChange={(next) => {
            setKind(next as Kind)
            setIds([])
          }} />
        <Picks label={say(`part_${kind}`)} value={ids} error={ids.length ? undefined : say("choose_one")} onChange={setIds}
          options={objects(document, kind).filter(({ value }) => !Object.hasOwn(restricted, value))} />
      </div>}
      <h3>{say("visibility_who")}</h3>
      <p className="hint">{say("visibility_who_hint")}</p>
      <div className="form-grid">
        <UsersField document={document} value={audience.users} onChange={(users) => setAudience({ ...audience, users })} />
        <ScopeField value={audience.scope} onChange={(scope) => setAudience({ ...audience, scope })} />
      </div>
      <Notice>{say("visibility_narrows")}</Notice>
    </Form>
  )
}
