import { ArrowDown, ArrowUp, ChevronRight, Pencil, X } from "lucide-react"
import { useId, useState, type ReactNode } from "react"
import type { ConfigDocument, Provider, RewriteRule } from "@/api/types"
import { Switch } from "@/components/ui/switch"
import type { Edit } from "@/lib/draft"
import { cn } from "@/lib/utils"
import { Field, IconButton, Menu, TextField, type MenuItem } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Panel, SearchBox } from "@/ui/provider-parts"
import { SearchableSelect } from "@/ui/searchable-select"
import { Status } from "@/ui/status"
import { allows } from "./applies"
import { AddButton, Notice, Picks } from "./fields"
import { move } from "./model"
import { PRESETS, type Preset } from "./presets"
import { newRewrite, RewriteForm, useRewriteText } from "./rewrites"
import { bindingsOf, editSet, ownRewrites, usersOf, withBindings, withoutSet, withSet, type RuleSet } from "./sets"
import { useText } from "./text"

interface Props { document: ConfigDocument; edit: Edit; readOnly: boolean }

function AddSet({ onAdd }: { onAdd: (name: string, preset?: Preset) => void }) {
  const { say } = useText()
  return <Menu named label={say("set_add")} items={[
    { label: say("set_blank"), onSelect: () => onAdd(say("set_new")) },
    ...PRESETS.map((preset) => ({ label: say(`preset_${preset.id}`), onSelect: () => onAdd(say(`preset_${preset.id}`), preset) })),
  ]} />
}

/** A row that opens its editor in place. Reading stays possible where changes are not. */
function SetRow({ place, title, status, readOnly, open, onToggle, enabled, onEnable, items, children }: {
  place?: number
  title: string
  status: ReactNode
  readOnly: boolean
  open: boolean
  onToggle: () => void
  enabled: boolean
  onEnable: (enabled: boolean) => void
  items: MenuItem[]
  children: ReactNode
}) {
  const { say } = useText()
  const content = useId()
  return (
    <li className="border-b border-border last:border-b-0">
      <div className="flex items-center gap-2 py-2">
        {place !== undefined && <span aria-hidden className="w-5 shrink-0 text-muted-foreground tabular-nums">{place}</span>}
        <button type="button" aria-expanded={open} aria-controls={content} onClick={onToggle}
          className="flex min-h-(--control) min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md border-0 bg-transparent p-0 text-start text-foreground">
          <ChevronRight size={16} aria-hidden className={cn("shrink-0 text-muted-foreground transition-transform", open && "rotate-90")} />
          <span className="min-w-0 [overflow-wrap:anywhere]">
            <span className={cn("block font-medium", !enabled && "font-normal text-muted-foreground")}>{title}</span>
            <span className="block text-[13px] text-muted-foreground">{status}</span>
          </span>
        </button>
        <fieldset disabled={readOnly} className="flex shrink-0 items-center gap-2">
          <Switch aria-label={say("set_enabled", { name: title })} checked={enabled} onCheckedChange={onEnable} />
          <Menu label={say("more_item", { id: title })} items={items} />
        </fieldset>
      </div>
      <div id={content} hidden={!open}>
        {open && <fieldset disabled={readOnly} className="grid grid-cols-[minmax(0,1fr)] gap-4 pt-1 pb-5 sm:pl-6">{children}</fieldset>}
      </div>
    </li>
  )
}

function SetEditor({ set, document, edit, onRewrite }: { set: RuleSet; document: ConfigDocument; edit: Edit; onRewrite: (rule: RewriteRule | null) => void }) {
  const { say } = useText()
  const describe = useRewriteText()
  const rules = new Map(document.rewrites.map((rule) => [rule.name, rule]))
  const change = (next: (rewrites: string[]) => string[]) => editSet(edit, set.id, ({ rewrites }) => ({ rewrites: next(rewrites) }))
  return (
    <>
      <div className="grid items-start gap-4 sm:grid-cols-2">
        <TextField required label={say("set_name")} value={set.name} error={set.name.trim() ? undefined : say("set_name_missing")}
          onChange={(name) => editSet(edit, set.id, () => ({ name }))} />
        <Picks label={say("rewrites")} hint={say("apply_order")} value={set.rewrites}
          options={document.rewrites.map(({ name }) => ({ value: name, label: name }))} onChange={(rewrites) => change(() => rewrites)} />
      </div>
      {set.rewrites.length
        ? <ol className="m-0 list-none border-y border-border p-0" aria-label={say("rewrites")}>
            {set.rewrites.map((name, index) => {
              const rule = rules.get(name)
              const text = rule && describe(rule)
              return (
                <li key={name} className="grid grid-cols-[1.25rem_minmax(0,1fr)] gap-x-2 border-b border-border py-2 last:border-b-0 sm:grid-cols-[1.25rem_minmax(0,1fr)_auto]">
                  <span aria-hidden className="text-muted-foreground tabular-nums">{index + 1}</span>
                  <div className="min-w-0 [overflow-wrap:anywhere]">
                    <code>{name}</code>
                    {text
                      ? <p className="text-[13px] text-muted-foreground">{text.title} · {text.details.map((detail, i) => <span key={i}>{i > 0 && " · "}{detail}</span>)}</p>
                      : <Notice tone="fault">{say("rewrite_missing")}</Notice>}
                  </div>
                  <div className="col-start-2 flex sm:col-start-3">
                    <IconButton icon={ArrowUp} label={say("up_item", { id: name })} disabled={index === 0} onClick={() => change((list) => move(list, index, -1))} />
                    <IconButton icon={ArrowDown} label={say("down_item", { id: name })} disabled={index === set.rewrites.length - 1} onClick={() => change((list) => move(list, index, 1))} />
                    {rule && text?.editable && <IconButton icon={Pencil} label={say("edit_item", { id: name })} onClick={() => onRewrite(rule)} />}
                    <IconButton icon={X} label={say("set_leave", { id: name })} onClick={() => change((list) => list.filter((item) => item !== name))} />
                  </div>
                </li>
              )
            })}
          </ol>
        : <p className="text-muted-foreground">{say("set_empty")}</p>}
      <div><AddButton onClick={() => onRewrite(null)}>{say("rewrite_add")}</AddButton></div>
    </>
  )
}

/** The dialogs of a list of sets. They stay outside the list, which can be disabled or filtered. */
function useSetDialogs({ document, edit }: Pick<Props, "document" | "edit">) {
  const { say } = useText()
  const [rewrite, setRewrite] = useState<{ set: string; rule: RewriteRule | null } | null>(null)
  const [removing, setRemoving] = useState<RuleSet | null>(null)
  const users = removing ? usersOf(document, removing.id) : []
  const own = removing ? ownRewrites(document, removing.id).length : 0
  const kept = removing ? removing.rewrites.length - own : 0
  const dialogs = <>
    {rewrite && <RewriteForm document={document} edit={edit} rule={rewrite.rule ?? newRewrite(document)} original={rewrite.rule?.name ?? null} onClose={() => setRewrite(null)}
      include={rewrite.rule ? undefined : (current, name) => ({
        ...current, rule_sets: current.rule_sets.map((set) => (set.id === rewrite.set ? { ...set, rewrites: [...set.rewrites, name] } : set)),
      })} />}
    {removing && <Confirm danger title={say("delete_title", { id: removing.name })} action={say("delete")} onClose={() => setRemoving(null)}
      run={() => Promise.resolve(edit((current) => withoutSet(current, removing.id)))}>
      <p>{users.length ? say("set_delete_used", { list: users.map(({ name, id }) => name || id).join(", ") }) : say("set_delete")}</p>
      {own > 0 && <p>{say("set_delete_own", { count: own })}</p>}
      {kept > 0 && <p>{say("set_delete_kept", { count: kept })}</p>}
      <p>{say("draft_note")}</p>
    </Confirm>}
  </>
  return { dialogs, setRemoving, openRewrite: (set: string) => (rule: RewriteRule | null) => setRewrite({ set, rule }) }
}

export function RuleSets({ document, edit, readOnly }: Props) {
  const { say } = useText()
  const [open, setOpen] = useState<string | null>(null)
  const [query, setQuery] = useState("")
  const { dialogs, setRemoving, openRewrite } = useSetDialogs({ document, edit })
  const needle = query.trim().toLowerCase()
  const shown = document.rule_sets.filter((set) => !needle || [set.id, set.name, ...set.rewrites].join("\n").toLowerCase().includes(needle))
  const add = (name: string, preset?: Preset) => {
    const added = withSet(document, name, preset)
    edit((current) => withSet(current, name, preset).document)
    setQuery("")
    setOpen(added.id)
  }
  return (
    <Panel title={say("sets")} count={document.rule_sets.length} tools={<fieldset disabled={readOnly}><AddSet onAdd={add} /></fieldset>}>
      <p className="hint mb-3">{say("sets_note")}</p>
      {document.rule_sets.length > 0 && <SearchBox className="mb-2 max-w-sm" label={say("sets_find")} value={query} onChange={setQuery} />}
      {shown.length
        ? <ul className="m-0 list-none border-y border-border p-0" aria-label={say("sets")}>
            {shown.map((set) => {
              const users = usersOf(document, set.id)
              return (
                <SetRow key={set.id} title={set.name || set.id} readOnly={readOnly} open={open === set.id} onToggle={() => setOpen(open === set.id ? null : set.id)}
                  status={<>{say("set_counts", { rewrites: set.rewrites.length, providers: users.length })}</>}
                  enabled={set.enabled} onEnable={(enabled) => editSet(edit, set.id, () => ({ enabled }))}
                  items={[{ label: say("delete"), danger: true, onSelect: () => setRemoving(set) }]}>
                  <SetEditor set={set} document={document} edit={edit} onRewrite={openRewrite(set.id)} />
                  <Users set={set.id} document={document} edit={edit} />
                </SetRow>
              )
            })}
          </ul>
        : <p className="border-y border-border py-6 text-muted-foreground">{say(document.rule_sets.length ? "found_none" : "sets_none")}</p>}
      {dialogs}
    </Panel>
  )
}

/** Attach the set to several providers at once. It goes last in each of them. */
function Users({ set, document, edit }: { set: string; document: ConfigDocument; edit: Edit }) {
  const { say } = useText()
  const users = usersOf(document, set).map(({ id }) => id)
  return <Picks label={say("set_users")} hint={say("set_users_hint")} value={users}
    options={document.providers.map(({ id, name }) => ({ value: id, label: name || id }))}
    onChange={(next) => edit((current) => {
      const removed = users.filter((id) => !next.includes(id))
      const added = next.filter((id) => !users.includes(id))
      const without = removed.reduce((value, id) => withBindings(value, id, (list) => list.filter((item) => item.rule_set !== set)), current)
      return added.reduce((value, id) => withBindings(value, id, (list) => [...list, { rule_set: set, enabled: true }]), without)
    })} />
}

export function ProviderSets({ document, edit, readOnly, provider }: Props & { provider: Provider }) {
  const { say } = useText()
  const [open, setOpen] = useState<string | null>(null)
  const { dialogs, openRewrite } = useSetDialogs({ document, edit })
  const bindings = bindingsOf(document, provider.id)
  const sets = new Map(document.rule_sets.map((set) => [set.id, set]))
  const free = document.rule_sets.filter(({ id }) => !bindings.some((binding) => binding.rule_set === id))
  const change = (next: (list: typeof bindings) => typeof bindings) => edit((current) => withBindings(current, provider.id, next))
  const bind = (value: ConfigDocument, id: string) => withBindings(value, provider.id, (list) =>
    list.some((binding) => binding.rule_set === id) ? list : [...list, { rule_set: id, enabled: true }])
  const add = (name: string, preset?: Preset) => {
    const { id } = withSet(document, name, preset)
    edit((current) => {
      const added = withSet(current, name, preset)
      return bind(added.document, added.id)
    })
    setOpen(id)
  }
  const broader = document.accounting.rules.rewrites.filter((rule) => !rule.disabled && allows(document, rule.when, provider))
  return (
    <Panel title={say("sets")} count={bindings.length} tools={<fieldset disabled={readOnly}><AddSet onAdd={add} /></fieldset>}>
      <p className="hint mb-3">{say("bindings_note")}</p>
      {free.length > 0 && <fieldset disabled={readOnly} className="mb-3 max-w-sm">
        <Field label={say("set_bind")}>
          {(field) => <SearchableSelect {...field} label={say("set_bind")} value="" options={free.map(({ id, name }) => ({ value: id, label: name || id }))}
            onChange={(id) => edit((current) => bind(current, id))} />}
        </Field>
      </fieldset>}
      {bindings.length
        ? <ol className="m-0 list-none border-y border-border p-0" aria-label={say("sets")}>
            {bindings.map((binding, index) => {
              const id = binding.rule_set
              const set = sets.get(id)
              const users = usersOf(document, id).length
              return (
                <SetRow key={id} place={index + 1} title={set?.name || id} readOnly={readOnly} open={open === id} onToggle={() => setOpen(open === id ? null : id)}
                  status={!set ? <Status tone="fault">{say("set_missing")}</Status> : <>
                    {say("set_counts", { rewrites: set.rewrites.length, providers: users })}
                    {!set.enabled && <> · <Status tone="caution">{say("set_off")}</Status></>}
                  </>}
                  enabled={binding.enabled} onEnable={(enabled) => change((list) => list.map((item) => (item.rule_set === id ? { ...item, enabled } : item)))}
                  items={[
                    { label: say("up"), disabled: index === 0, onSelect: () => change((list) => move(list, index, -1)) },
                    { label: say("down"), disabled: index === bindings.length - 1, onSelect: () => change((list) => move(list, index, 1)) },
                    { label: say("set_unbind"), danger: true, onSelect: () => change((list) => list.filter((item) => item.rule_set !== id)) },
                  ]}>
                  {set && <>
                    {users > 1 && <Notice>{say("set_shared", { count: users })}</Notice>}
                    <SetEditor set={set} document={document} edit={edit} onRewrite={openRewrite(id)} />
                  </>}
                </SetRow>
              )
            })}
          </ol>
        : <p className="border-y border-border py-6 text-muted-foreground">{say("bindings_none")}</p>}
      {broader.length > 0 && <div className="mt-6">
        <h3 className="border-b border-border pb-2 text-muted-foreground">{say("bindings_broader")}</h3>
        <ul className="m-0 list-none p-0">
          {broader.map((rule) => <li key={rule.id} className="border-b border-border py-2 [overflow-wrap:anywhere]"><code>{rule.id}</code> <span className="text-muted-foreground">{rule.then.join(" → ")}</span></li>)}
        </ul>
      </div>}
      {dialogs}
    </Panel>
  )
}
