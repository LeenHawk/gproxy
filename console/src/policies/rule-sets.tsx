import { ArrowDown, ArrowUp, ChevronRight, Pencil, Trash2, Unlink } from "lucide-react"
import { useId, useState, type ReactNode } from "react"
import type { ConfigDocument, Provider, RewriteRule } from "@/api/types"
import { Switch } from "@/components/ui/switch"
import type { Edit } from "@/lib/draft"
import { cn } from "@/lib/utils"
import { Actions, Field, IconButton, TextField, type MenuItem } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Panel, SearchBox } from "@/ui/provider-parts"
import { SearchableSelect } from "@/ui/searchable-select"
import { Status } from "@/ui/status"
import { allows } from "./applies"
import { AddButton, Form, Notice, Picks, Rows, type Row } from "./fields"
import { move, rewriteEdit } from "./model"
import { PresetPicker } from "./preset-picker"
import type { Picked } from "./presets"
import { ConditionForm, newRewrite, RewriteForm, RewriteLine, targetsOf, useClauseText, useRewriteText } from "./rewrites"
import { bindingsOf, editGroup, editSet, ownRewrites, rewritesOf, usersOf, withBindings, withCondition, withoutGroup, withoutSet, withPreset, withSet, type RuleSet } from "./sets"
import { useText } from "./text"

interface Props { document: ConfigDocument; edit: Edit; readOnly: boolean }

function AddSet({ readOnly, onAdd, onPreset, className }: { readOnly: boolean; onAdd: (name: string) => void; onPreset: () => void; className?: string }) {
  const { say } = useText()
  return (
    <fieldset disabled={readOnly} className={cn("flex flex-wrap gap-2", className)}>
      <AddButton onClick={onPreset}>{say("preset_add")}</AddButton>
      <AddButton onClick={() => onAdd(say("set_new"))}>{say("set_add")}</AddButton>
    </fieldset>
  )
}

/** Where a new rewrite goes, and what it has in common with those already there. */
type OpenRewrite = (group: number, rule: RewriteRule | null, side?: "request" | "response", when?: string) => void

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
      <div className="flex items-center gap-2 py-1">
        {place !== undefined && <span aria-hidden className="w-5 shrink-0 text-muted-foreground tabular-nums">{place}</span>}
        <button type="button" aria-expanded={open} aria-controls={content} onClick={onToggle}
          className="flex min-h-(--control) min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md border-0 bg-transparent p-0 text-start text-foreground">
          <ChevronRight size={16} aria-hidden className={cn("shrink-0 text-muted-foreground transition-transform", open && "rotate-90")} />
          <span className="min-w-0 flex-1 items-center gap-4 [overflow-wrap:anywhere] sm:flex">
            <span className={cn("block min-w-0 flex-1 font-medium", !enabled && "font-normal text-muted-foreground")}>{title}</span>
            <span className="block min-w-0 text-[13px] text-muted-foreground">{status}</span>
          </span>
        </button>
        <fieldset disabled={readOnly} className="flex shrink-0 items-center gap-2">
          <Switch aria-label={say("set_enabled", { name: title })} checked={enabled} onCheckedChange={onEnable} />
          <Actions label={say("more_item", { id: title })} items={items} />
        </fieldset>
      </div>
      <div id={content} hidden={!open}>
        {open && <fieldset disabled={readOnly} className="grid grid-cols-[minmax(0,1fr)] gap-4 pt-1 pb-5 sm:pl-6">{children}</fieldset>}
      </div>
    </li>
  )
}

function SetEditor({ set, document, edit, onRewrite, children }: {
  set: RuleSet
  document: ConfigDocument
  edit: Edit
  onRewrite: OpenRewrite
  children?: ReactNode
}) {
  const { say } = useText()
  const [opened, setOpened] = useState<number[]>(set.groups.length === 1 ? [0] : [])
  const [naming, setNaming] = useState<number | null>(null)
  const [picking, setPicking] = useState(false)
  const [removing, setRemoving] = useState<number | null>(null)
  const swap = (index: number, by: -1 | 1) => {
    editSet(edit, set.id, ({ groups }) => ({ groups: move(groups, index, by) }))
    setOpened(opened.map((item) => (item === index ? index + by : item === index + by ? index : item)))
  }
  const rename = (index: number, name: string) => {
    if (index < set.groups.length) return editGroup(edit, set.id, index, () => ({ name }))
    editSet(edit, set.id, ({ groups }) => ({ groups: [...groups, { name, rewrites: [] }] }))
    setOpened([...opened, index])
  }
  const own = removing === null ? 0 : ownRewrites(document, set.id, removing).length
  const kept = removing === null ? 0 : (set.groups[removing]?.rewrites.length ?? 0) - own
  return (
    <>
      <div className="grid items-start gap-4 sm:grid-cols-2">
        <TextField required label={say("set_name")} value={set.name} error={set.name.trim() ? undefined : say("set_name_missing")}
          onChange={(name) => editSet(edit, set.id, () => ({ name }))} />
        {children}
      </div>
      <div>
        <h3 className="border-b border-border pb-2">{say("groups")} <span className="ml-1 text-[13px] font-normal text-muted-foreground">{say("runs_down")}</span></h3>
        {set.groups.length
          ? <ol className="m-0 list-none p-0" aria-label={say("groups")}>
              {set.groups.map((group, index) => (
                <Group key={index} set={set} index={index} document={document} edit={edit} open={opened.includes(index)}
                  onToggle={() => setOpened(opened.includes(index) ? opened.filter((item) => item !== index) : [...opened, index])}
                  onRewrite={(...rewrite) => onRewrite(index, ...rewrite)}
                  items={[
                    { icon: Pencil, label: say("rename"), onSelect: () => setNaming(index) },
                    { icon: ArrowUp, label: say("up"), disabled: index === 0, onSelect: () => swap(index, -1) },
                    { icon: ArrowDown, label: say("down"), disabled: index === set.groups.length - 1, onSelect: () => swap(index, 1) },
                    { icon: Trash2, label: say("delete"), danger: true, onSelect: () => setRemoving(index) },
                  ]} name={group.name || say("group_unnamed")} />
              ))}
            </ol>
          : <p className="py-3 text-muted-foreground">{say("set_empty")}</p>}
      </div>
      <div className="flex flex-wrap gap-2">
        <AddButton onClick={() => setNaming(set.groups.length)}>{say("rewrite_group_add")}</AddButton>
        <AddButton onClick={() => setPicking(true)}>{say("preset_add")}</AddButton>
      </div>
      {picking && <PresetPicker document={document} providers={usersOf(document, set.id)} onClose={() => setPicking(false)}
        onPick={(picked) => edit((current) => withPreset(current, set.id, picked))} />}
      {naming !== null && <GroupName value={set.groups[naming]?.name ?? ""} isNew={naming === set.groups.length} onSave={(name) => rename(naming, name)} onClose={() => setNaming(null)} />}
      {removing !== null && <Confirm danger title={say("delete_title", { id: set.groups[removing]?.name || say("group_unnamed") })} action={say("delete")} onClose={() => setRemoving(null)}
        run={() => {
          edit((current) => withoutGroup(current, set.id, removing))
          setOpened(opened.filter((item) => item !== removing).map((item) => (item > removing ? item - 1 : item)))
          return Promise.resolve()
        }}>
        <p>{say("rewrite_group_delete", { count: own })}</p>
        {kept > 0 && <p>{say("set_delete_kept", { count: kept })}</p>}
      </Confirm>}
    </>
  )
}

function GroupName({ value, isNew, onSave, onClose }: { value: string; isNew: boolean; onSave: (name: string) => void; onClose: () => void }) {
  const { say } = useText()
  const [name, setName] = useState(value)
  return (
    <Form title={say(isNew ? "rewrite_group_add" : "rename")} onClose={onClose} onSave={() => onSave(name.trim())}>
      <TextField required label={say("rewrite_group_name")} placeholder={say("rewrite_group_example")} value={name} onChange={setName} />
    </Form>
  )
}

/** Rewrites with a common purpose. A condition they all have is shown once. */
function Group({ set, index, name, document, edit, open, onToggle, onRewrite, items }: {
  set: RuleSet
  index: number
  name: string
  document: ConfigDocument
  edit: Edit
  open: boolean
  onToggle: () => void
  onRewrite: (rule: RewriteRule | null, side?: "request" | "response", when?: string) => void
  items: MenuItem[]
}) {
  const { say } = useText()
  const describe = useRewriteText()
  const clauseText = useClauseText()
  const content = useId()
  const { rewrites } = set.groups[index]!
  const rules = new Map(document.rewrites.map((rule) => [rule.name, rule]))
  const used = new Set(rewritesOf(set))
  const others = document.rewrites.filter((rule) => !used.has(rule.name))
  const [conditioning, setConditioning] = useState(false)
  const present = rewrites.flatMap((item) => rules.get(item) ?? [])
  const conditions = new Set(present.map((rule) => rewriteEdit(rule).when))
  const shared = conditions.size === 1 ? [...conditions][0] : undefined
  const side = present.length && present.every((rule) => "response" in rule) ? "response" : "request"
  const change = (next: (list: string[]) => string[]) => editGroup(edit, set.id, index, (group) => ({ rewrites: next(group.rewrites) }))
  const transfer = (id: string, to: number) => editSet(edit, set.id, ({ groups }) => ({
    groups: groups.map((group, i) => (i === index ? { ...group, rewrites: group.rewrites.filter((item) => item !== id) } : i === to ? { ...group, rewrites: [...group.rewrites, id] } : group)),
  }))
  const rows = rewrites.map((id, place): Row => {
    const rule = rules.get(id)
    return {
      id,
      title: id,
      line: rule && <RewriteLine rule={rule} shared={shared} />,
      notes: rule ? [] : [say("rewrite_missing")],
      edit: rule && describe(rule).editable ? () => onRewrite(rule) : undefined,
      items: [
        { icon: ArrowUp, label: say("up"), disabled: place === 0, onSelect: () => change((list) => move(list, place, -1)) },
        { icon: ArrowDown, label: say("down"), disabled: place === rewrites.length - 1, onSelect: () => change((list) => move(list, place, 1)) },
        ...set.groups.flatMap((group, to) => (to === index ? [] : [{ label: say("move_to", { name: group.name || say("group_unnamed") }), onSelect: () => transfer(id, to) }])),
        { icon: Unlink, label: say("set_leave"), danger: true, onSelect: () => change((list) => list.filter((item) => item !== id)) },
      ],
    }
  })
  return (
    <li className="border-b border-border">
      <div className="flex items-center gap-2 py-1">
        <button type="button" aria-expanded={open} aria-controls={content} onClick={onToggle}
          className="flex min-h-(--control) min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md border-0 bg-transparent p-0 text-start text-foreground">
          <ChevronRight size={16} aria-hidden className={cn("shrink-0 text-muted-foreground transition-transform", open && "rotate-90")} />
          <span className="min-w-0 [overflow-wrap:anywhere]">
            <span className="font-medium">{name}</span> <span className="ml-1 text-[13px] text-muted-foreground tabular-nums">{say("set_size", { count: rewrites.length })}</span>
            {shared && <span className="block text-[13px] text-muted-foreground">{say("if")} {clauseText(shared)}</span>}
          </span>
        </button>
        {conditions.size === 1 && <IconButton icon={Pencil} label={say("group_when", { name })} onClick={() => setConditioning(true)} />}
        <Actions label={say("more_item", { id: name })} items={items} />
      </div>
      {conditioning && <ConditionForm document={document} rules={present} title={say("group_when", { name })} onClose={() => setConditioning(false)}
        onSave={(when) => edit((current) => withCondition(current, set.id, index, when))} />}
      <div id={content} hidden={!open}>
        {open && <div className="grid gap-3 pb-4 sm:pl-6">
          {rows.length > 0 && <div className="border-t border-border"><Rows numbered label={name} rows={rows} /></div>}
          <div className="flex flex-wrap items-end gap-3">
            <AddButton onClick={() => onRewrite(null, side, shared)}>{say("rewrite_add")}</AddButton>
            {others.length > 0 && <div className="w-full max-w-xs">
              <Field label={say("rewrite_existing")}>
                {(field) => <SearchableSelect {...field} label={say("rewrite_existing")} value="" options={others.map((rule) => ({ value: rule.name, label: `${targetsOf(rule, say)} · ${rule.name}` }))}
                  onChange={(id) => change((list) => [...list, id])} />}
              </Field>
            </div>}
          </div>
        </div>}
      </div>
    </li>
  )
}

/** The dialogs of a list of sets. They stay outside the list, which can be disabled or filtered. */
function useSetDialogs({ document, edit }: Pick<Props, "document" | "edit">) {
  const { say } = useText()
  const [rewrite, setRewrite] = useState<{ set: string; group: number; rule: RewriteRule; isNew: boolean } | null>(null)
  const [removing, setRemoving] = useState<RuleSet | null>(null)
  const users = removing ? usersOf(document, removing.id) : []
  const own = removing ? ownRewrites(document, removing.id).length : 0
  const kept = removing ? rewritesOf(removing).length - own : 0
  const dialogs = <>
    {rewrite && <RewriteForm document={document} edit={edit} rule={rewrite.rule} original={rewrite.isNew ? null : rewrite.rule.name} onClose={() => setRewrite(null)}
      include={!rewrite.isNew ? undefined : (current, name) => ({
        ...current, rule_sets: current.rule_sets.map((set) => (set.id === rewrite.set
          ? { ...set, groups: set.groups.map((group, index) => (index === rewrite.group ? { ...group, rewrites: [...group.rewrites, name] } : group)) } : set)),
      })} />}
    {removing && <Confirm danger title={say("delete_title", { id: removing.name })} action={say("delete")} onClose={() => setRemoving(null)}
      run={() => Promise.resolve(edit((current) => withoutSet(current, removing.id)))}>
      <p>{users.length ? say("set_delete_used", { list: users.map(({ name, id }) => name || id).join(", ") }) : say("set_delete")}</p>
      {own > 0 && <p>{say("set_delete_own", { count: own })}</p>}
      {kept > 0 && <p>{say("set_delete_kept", { count: kept })}</p>}
    </Confirm>}
  </>
  return { dialogs, setRemoving, openRewrite: (set: string): OpenRewrite => (group, rule, side, when) =>
    setRewrite({ set, group, rule: rule ?? newRewrite(document, side, when), isNew: !rule }) }
}

export function RuleSets({ document, edit, readOnly, views }: Props & { views: ReactNode }) {
  const { say } = useText()
  const [open, setOpen] = useState<string | null>(null)
  const [added, setAdded] = useState<string | null>(null)
  const [picking, setPicking] = useState(false)
  const [query, setQuery] = useState("")
  const { dialogs, setRemoving, openRewrite } = useSetDialogs({ document, edit })
  const needle = query.trim().toLowerCase()
  const shown = document.rule_sets.filter((set) => !needle || [set.id, set.name, ...set.groups.map((group) => group.name), ...rewritesOf(set)].join("\n").toLowerCase().includes(needle))
  const filled = needle ? shown : shown.filter((set) => rewritesOf(set).length > 0 || set.id === added)
  const blank = needle ? [] : shown.filter((set) => !filled.includes(set))
  const add = (name: string, picked?: Picked) => {
    const { id } = withSet(document, name, picked)
    edit((current) => withSet(current, name, picked).document)
    setQuery("")
    setAdded(id)
    setOpen(id)
  }
  const list = (sets: RuleSet[]) => (
    <ul className="m-0 list-none border-y border-border p-0" aria-label={say("sets")}>
      {sets.map((set) => {
        const users = usersOf(document, set.id).map(({ id, name }) => name || id).join(", ")
        return (
          <SetRow key={set.id} title={set.name || set.id} readOnly={readOnly} open={open === set.id} onToggle={() => setOpen(open === set.id ? null : set.id)}
            status={<span className="flex gap-4 sm:grid sm:w-80 sm:grid-cols-[7rem_minmax(0,1fr)]">
              <span className="shrink-0 tabular-nums">{say("set_size", { count: rewritesOf(set).length })}</span>
              <span className="truncate" title={users}>{users || say("unused")}</span>
            </span>}
            enabled={set.enabled} onEnable={(enabled) => editSet(edit, set.id, () => ({ enabled }))}
            items={[{ icon: Trash2, label: say("delete"), danger: true, onSelect: () => setRemoving(set) }]}>
            <SetEditor set={set} document={document} edit={edit} onRewrite={openRewrite(set.id)}>
              <Users set={set.id} document={document} edit={edit} />
            </SetEditor>
          </SetRow>
        )
      })}
    </ul>
  )
  return (
    <>
      <div className="mb-3 flex flex-wrap items-center gap-3">
        {views}
        <SearchBox className="w-full max-w-xs" label={say("sets_find")} value={query} onChange={setQuery} />
        <AddSet className="sm:ml-auto" readOnly={readOnly} onAdd={add} onPreset={() => setPicking(true)} />
      </div>
      {filled.length > 0 && list(filled)}
      {!shown.length && <p className="border-y border-border py-6 text-muted-foreground">{say(document.rule_sets.length ? "found_none" : "sets_none")}</p>}
      {blank.length > 0 && <details className="fold mt-6">
        <summary>{say("sets_blank")}<small>{blank.length}</small></summary>
        {list(blank)}
      </details>}
      {picking && <PresetPicker document={document} providers={[]} onClose={() => setPicking(false)} onPick={(picked) => add(picked.name, picked)} />}
      {dialogs}
    </>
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
  const [picking, setPicking] = useState(false)
  const { dialogs, openRewrite } = useSetDialogs({ document, edit })
  const bindings = bindingsOf(document, provider.id)
  const sets = new Map(document.rule_sets.map((set) => [set.id, set]))
  const free = document.rule_sets.filter(({ id }) => !bindings.some((binding) => binding.rule_set === id))
  const change = (next: (list: typeof bindings) => typeof bindings) => edit((current) => withBindings(current, provider.id, next))
  const bind = (value: ConfigDocument, id: string) => withBindings(value, provider.id, (list) =>
    list.some((binding) => binding.rule_set === id) ? list : [...list, { rule_set: id, enabled: true }])
  const add = (name: string, picked?: Picked) => {
    const { id } = withSet(document, name, picked)
    edit((current) => {
      const added = withSet(current, name, picked)
      return bind(added.document, added.id)
    })
    setOpen(id)
  }
  const broader = document.accounting.rules.rewrites.filter((rule) => !rule.disabled && allows(document, rule.when, provider))
  return (
    <Panel title={say("sets")} count={bindings.length} tools={<AddSet readOnly={readOnly} onAdd={add} onPreset={() => setPicking(true)} />}>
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
                    {say("set_counts", { rewrites: rewritesOf(set).length, providers: users })}
                    {!set.enabled && <> · <Status tone="caution">{say("set_off")}</Status></>}
                  </>}
                  enabled={binding.enabled} onEnable={(enabled) => change((list) => list.map((item) => (item.rule_set === id ? { ...item, enabled } : item)))}
                  items={[
                    { icon: ArrowUp, label: say("up"), disabled: index === 0, onSelect: () => change((list) => move(list, index, -1)) },
                    { icon: ArrowDown, label: say("down"), disabled: index === bindings.length - 1, onSelect: () => change((list) => move(list, index, 1)) },
                    { icon: Unlink, label: say("set_unbind"), danger: true, onSelect: () => change((list) => list.filter((item) => item.rule_set !== id)) },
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
      {picking && <PresetPicker document={document} providers={[provider]} onClose={() => setPicking(false)} onPick={(picked) => add(picked.name, picked)} />}
      {dialogs}
    </Panel>
  )
}
