import { ArrowDown, ArrowUp, ChevronRight, Plus, Power, PowerOff, Trash2 } from "lucide-react"
import { useState, type ReactNode } from "react"
import { CacheTargetValues, TextPositionValues } from "@/api/types"
import type { CacheTarget, ConfigDocument, JsonValue, PolicyRules, RewriteAction, RewriteEdit, RewriteRule, RewriteTarget, TextPosition } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { JsonField } from "@/ui/advanced"
import { Button, Field, IconButton, SelectField, TextField, Toggle } from "@/ui/controls"
import { RadioEntries } from "@/ui/entries"
import { SearchBox } from "@/ui/provider-parts"
import { Status } from "@/ui/status"
import { ConditionFields, useConditionText } from "./condition"
import { AddButton, Form, IdField, Notice, Picks, Rows, ValueField, ValueText, type Row } from "./fields"
import {
  anyRequest, editRules, formatClauses, freeId, idTaken, move, neverMatches, OPERATIONS, parseClauses, put, rewriteEdit, rewriteUses,
  nativeModels, publicModels, type Clause, type Scalar,
} from "./model"
import { boundRewrites, rewritesOf } from "./sets"
import { useText, type Say } from "./text"

// A rewrite says what to change. An application rule says for which requests.

type ApplyRule = PolicyRules["rewrites"][number]
interface Props { document: ConfigDocument; edit: Edit }

const ACTIONS = ["set", "replace", "replace_match", "merge", "insert", "remove", "capture", "set_from", "restore", "json_patch", "system_text", "cache_breakpoint"] as const
type ActionKind = (typeof ACTIONS)[number]
const TARGETS = ["json", "body", "header", "query"] as const
type TargetKind = (typeof TARGETS)[number]

const actionKind = (action: RewriteAction): ActionKind | undefined => ACTIONS.find((kind) => action === kind || (typeof action === "object" && kind in action))
const targetKind = (target: RewriteTarget): TargetKind | undefined => TARGETS.find((kind) => target === kind || (typeof target === "object" && kind in target))
const targetName = (target: RewriteTarget) => (typeof target === "string" ? "" : "json" in target ? target.json.path : "header" in target ? target.header : target.query)
export const targetsOf = (rule: RewriteRule, say: Say) => rewriteEdit(rule).targets.map((target) => targetName(target) || say("target_body")).join(", ")

/** Only JSON fields can be captured, and only requests have a prompt. */
const actionsFor = (target: TargetKind, side: "request" | "response"): readonly ActionKind[] => ({
  json: ["set", "replace", "replace_match", "merge", "insert", "remove", "capture", "set_from", "restore"] as const,
  body: side === "request" ? ["replace_match", "system_text", "cache_breakpoint", "json_patch"] as const : ["replace_match", "json_patch"] as const,
  header: ["set", "replace", "replace_match", "merge", "remove", "restore"] as const,
  query: ["set", "replace", "replace_match", "remove"] as const,
})[target]

const EMPTY: Record<ActionKind, RewriteAction> = {
  set: { set: "" }, replace: { replace: { from: "", to: "" } }, replace_match: { replace_match: { pattern: "", with: "" } }, merge: { merge: {} },
  insert: { insert: "" }, remove: "remove", capture: "capture", set_from: { set_from: "" }, restore: { restore: "" }, json_patch: { json_patch: [] },
  system_text: { system_text: { text: "", position: "append" } }, cache_breakpoint: { cache_breakpoint: { target: "system", index: null, ttl: null } },
}

const source = (action: RewriteAction) => (typeof action === "string" ? "" : "restore" in action ? action.restore : "set_from" in action ? action.set_from : "")

function actionText(action: RewriteAction, say: Say) {
  if (action === "remove" || action === "capture") return say(`action_text_${action}`)
  if (typeof action === "string") return say("newer")
  if ("set" in action) return <>{say("action_text_set")} <ValueText value={action.set} /></>
  if ("replace" in action) return <>{say("action_text_replace")} <ValueText value={action.replace.from} /> → <ValueText value={action.replace.to} /></>
  if ("replace_match" in action) return <>{say("action_text_replace_match")} <ValueText value={action.replace_match.pattern} /> → <ValueText value={action.replace_match.with} /></>
  if ("merge" in action) return <>{say("action_text_merge")} <ValueText value={action.merge} /></>
  if ("json_patch" in action) return <>{say("action_text_json_patch")} <ValueText value={action.json_patch} /></>
  if ("system_text" in action) return <>{say(`action_text_${action.system_text.position}`)} <ValueText value={action.system_text.text} /></>
  if ("cache_breakpoint" in action) {
    const { target, index, ttl } = action.cache_breakpoint
    return <>{say("action_text_cache_breakpoint")} {say(`cache_${target}`)}{index !== null && ` ${index}`}{ttl && `, ${ttl}`}</>
  }
  if ("insert" in action) return <>{say("action_text_insert")} <ValueText value={action.insert} /></>
  if ("set_from" in action) return say("action_text_set_from", { name: action.set_from })
  return "restore" in action ? say("action_text_restore", { name: action.restore }) : say("newer")
}

export function useClauseText() {
  const { say, word } = useText()
  return (when: string) => {
    const clauses = parseClauses(when)
    if (!clauses) return <>{say("expression")} <code>{when}</code></>
    return clauses.map(({ field, op, value }, index) => {
      const known = splitField(field)
      return <span key={index}>{index > 0 && ` ${say("and")} `}{word(`field_${known.base.replaceAll(".", "_")}`, known.base)}{known.rest && <> <code>{known.rest}</code></>} {say(OPERATORS[op] ?? "op_eq")}{!op.endsWith("has") && <> <ValueText value={value} /></>}</span>
    })
  }
}

/** What a rewrite changes, in words. */
export function useRewriteText() {
  const { say } = useText()
  const clauseText = useClauseText()
  return (rule: RewriteRule) => {
    const { targets, action, when, body } = rewriteEdit(rule)
    const on = targets[0] && targetKind(targets[0])
    const side = say("request" in rule ? "on_request" : "on_response")
    return {
      change: actionText(action, say),
      place: on ? <>{side} · {say(`target_${on}`)}{on !== "body" && <> <code>{targetName(targets[0]!)}</code></>}{targets.length > 1 && ` +${targets.length - 1}`}</> : say("newer"),
      targets: targets.map((target, index) => <li key={index}>{target === "body" ? say("target_body") : <code>{targetName(target)}</code>}{typeof target === "object" && "json" in target && target.json.event && <> {say("only_event", { event: target.json.event })}</>}</li>),
      condition: (when || body) && <>{say("if")} {when && clauseText(when)}{when && body && ` ${say("and")} `}{body && <>{say("body_filter")} <code>{body}</code></>}</>,
      editable: on !== undefined && actionKind(action) !== undefined,
    }
  }
}

/** One line, and all of it once opened. `shared` is a condition shown above the list. */
export function RewriteLine({ rule, sets, idle, shared }: { rule: RewriteRule; sets?: string; idle?: boolean; shared?: string }) {
  const { say } = useText()
  const { change, place, targets, condition } = useRewriteText()(rule)
  const { when, body } = rewriteEdit(rule)
  const own = condition && (when !== shared || body)
  return (
    <details className={sets === undefined ? "rewrite-line" : "rewrite-line placed"}>
      <summary>
        <ChevronRight size={16} aria-hidden />
        <span>{change}</span>
        <span>{place}</span>
        <span>{own && say("conditional")}</span>
        {sets !== undefined && <span title={sets}>{idle ? <Status tone="caution">{say("unused")}</Status> : sets}</span>}
      </summary>
      <div>
        <ul>{targets}</ul>
        {own && <p>{condition}</p>}
        {idle && <Notice>{say("rewrite_idle")}</Notice>}
        <small className="code">{rule.name}</small>
      </div>
    </details>
  )
}

/** A new rewrite, on the same side and under the same condition as its neighbours. */
export function newRewrite(document: ConfigDocument, side: "request" | "response" = "request", when?: string): RewriteRule {
  const name = freeName(document)
  const edit: RewriteEdit = { targets: [{ json: { path: "", event: null } }], action: { set: "" }, ...(when ? { when } : {}) }
  return side === "request" ? { name, request: edit } : { name, response: edit }
}

export function Rewrites({ document, edit, readOnly, views }: Props & { readOnly: boolean; views: ReactNode }) {
  const { say } = useText()
  const describe = useConditionText(document)
  const rewriteText = useRewriteText()
  const [query, setQuery] = useState("")
  const [editing, setEditing] = useState<{ rule: RewriteRule; original: string | null } | null>(null)
  const [applying, setApplying] = useState<{ rule: ApplyRule; isNew: boolean } | null>(null)
  const applications = document.accounting.rules.rewrites
  const applied = new Set([...applications.filter(({ disabled }) => !disabled).flatMap(({ then }) => then), ...boundRewrites(document)])
  const needle = query.trim().toLowerCase()
  const setsOf = (name: string) => document.rule_sets.flatMap((set) => set.groups.filter(({ rewrites }) => rewrites.includes(name)).map((group) => [group.name, set.name || set.id].filter(Boolean).join(" · "))).join(", ")
  const shown = document.rewrites.filter((rule) => !needle || `${rule.name}\n${targetsOf(rule, say)}\n${setsOf(rule.name)}`.toLowerCase().includes(needle))

  const rewrites = shown.map((rule): Row => {
    const users = rewriteUses(document, rule.name)
    const { change, editable } = rewriteText(rule)
    return {
      id: rule.name,
      title: change,
      line: <RewriteLine rule={rule} sets={setsOf(rule.name)} idle={!applied.has(rule.name)} />,
      edit: editable ? () => setEditing({ rule, original: rule.name }) : undefined,
      items: [],
      remove: {
        body: say("rewrite_delete"),
        blocked: users.length ? say("rewrite_used", { list: users.join(", ") }) : undefined,
        // An application without rewrites would be left behind without a purpose.
        run: () => {
          edit((current) => ({
            ...current,
            rewrites: current.rewrites.filter(({ name }) => name !== rule.name),
            rule_sets: current.rule_sets.map((set) => (rewritesOf(set).includes(rule.name)
              ? { ...set, groups: set.groups.map((group) => ({ ...group, rewrites: group.rewrites.filter((name) => name !== rule.name) })) } : set)),
          }))
          editRules(edit, "rewrites", (rules) => rules.flatMap((item) => {
            if (!item.then.includes(rule.name)) return [item]
            const then = item.then.filter((name) => name !== rule.name)
            return then.length ? [{ ...item, then }] : []
          }))
        },
      },
    }
  })
  const rules = applications.map((rule, index): Row => ({
    id: rule.id,
    title: rule.then.join(" → ") || say("nothing"),
    details: [describe.all(rule.when).join(" · ") || say("every_request")],
    notes: neverMatches(rule.when) ? [say("never_matches")] : [],
    disabled: rule.disabled,
    managedBy: rule.managed_by,
    edit: rule.managed_by ? undefined : () => setApplying({ rule, isNew: false }),
    items: [
      { icon: ArrowUp, label: say("up"), disabled: index === 0, onSelect: () => editRules(edit, "rewrites", (list) => move(list, index, -1)) },
      { icon: ArrowDown, label: say("down"), disabled: index === applications.length - 1, onSelect: () => editRules(edit, "rewrites", (list) => move(list, index, 1)) },
      ...(rule.managed_by ? [] : [{
        icon: rule.disabled ? Power : PowerOff,
        label: say(rule.disabled ? "enable" : "disable"),
        onSelect: () => editRules(edit, "rewrites", (list) => put(list, { ...rule, disabled: !rule.disabled })),
      }]),
    ],
    remove: rule.managed_by ? undefined : {
      body: say("apply_delete"),
      blocked: anchors(document, rule.id, say),
      run: () => editRules(edit, "rewrites", (list) => list.filter(({ id }) => id !== rule.id)),
    },
  }))
  return (
    <>
      <div className="mb-3 flex flex-wrap items-center gap-3">
        {views}
        <SearchBox className="w-full max-w-xs" label={say("rewrites_find")} value={query} onChange={setQuery} />
        <fieldset disabled={readOnly} className="sm:ml-auto"><AddButton onClick={() => setEditing({ original: null, rule: newRewrite(document) })}>{say("rewrite_add")}</AddButton></fieldset>
      </div>
      <fieldset className="plain" disabled={readOnly}>
        {rewrites.length ? <div className="border-y border-border"><Rows label={say("rewrites")} rows={rewrites} /></div> : <p className="border-y border-border py-6 text-muted-foreground">{say(document.rewrites.length ? "found_none" : "rewrites_none")}</p>}
        {document.rewrites.length > 0 && <details className="fold mt-6" open={rules.length > 0}>
          <summary>{say("applications")}<small>{rules.length}</small></summary>
          <div className="grid justify-items-start gap-3">
            <p className="hint">{say("applications_note")}</p>
            <AddButton onClick={() => setApplying({ isNew: true, rule: { id: freeId(document, "apply"), disabled: false, when: anyRequest(), then: [] } })}>{say("apply_add")}</AddButton>
            {rules.length > 0 && <div className="w-full"><Rows numbered label={say("applications")} rows={rules} /></div>}
          </div>
        </details>}
      </fieldset>
      {editing && <RewriteForm {...editing} document={document} edit={edit} onClose={() => setEditing(null)} />}
      {applying && <ApplyForm {...applying} document={document} edit={edit} onClose={() => setApplying(null)} />}
    </>
  )
}

/** Organizations place their own rules before a platform rule, which then has to stay. */
function anchors(document: ConfigDocument, id: string, say: Say): string | undefined {
  const organizations = Object.entries(document.offers).filter(([, offer]) => offer.before_rewrite === id).map(([organization]) => organization)
  return organizations.length ? say("anchor_used", { list: organizations.join(", ") }) : undefined
}

function freeName({ rewrites }: ConfigDocument): string {
  let number = 1
  while (rewrites.some(({ name }) => name === `rewrite_${number}`)) number += 1
  return `rewrite_${number}`
}

function ApplyForm({ document, edit, rule, isNew, onClose }: Props & { rule: ApplyRule; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const problem = !value.then.length || neverMatches(value.when) ? say("choose_missing") : undefined
  return (
    <Form title={say(isNew ? "apply_add" : "apply_edit")} onClose={onClose} problem={problem} onSave={() => editRules(edit, "rewrites", (rules) => put(rules, value))}>
      <Picks label={say("rewrites")} hint={say("apply_order")} error={value.then.length ? undefined : say("choose_one")} value={value.then}
        options={document.rewrites.map(({ name }) => ({ value: name, label: name }))} onChange={(then) => setValue({ ...value, then })} />
      {value.then.length > 1 && <p>{say("order")}: {value.then.join(" → ")}</p>}
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} value={value.when} onChange={(when) => setValue({ ...value, when })}
        parts={["scope", "users", "keys", "public_models", "operations", "providers", "upstream_models"]} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}

export function RewriteForm({ document, edit, rule, original, include, onClose }: Props & {
  rule: RewriteRule
  original: string | null
  /** Put a new rewrite to use in the same change, instead of applying it to every request. */
  include?: (document: ConfigDocument, name: string) => ConfigDocument
  onClose: () => void
}) {
  const { say } = useText()
  const [name, setName] = useState(rule.name)
  const [side, setSide] = useState<"request" | "response">("request" in rule ? "request" : "response")
  const [value, setValue] = useState<RewriteEdit>(rewriteEdit(rule))
  const [everywhere, setEverywhere] = useState(original === null && !include)
  const { targets, action, when, body } = value
  const on = targetKind(targets[0]!)!
  const kind = actionKind(action)!
  const set = (next: Partial<RewriteEdit>) => setValue({ ...value, ...next })
  const [unread, setUnread] = useState<string>()
  const blank = (next: TargetKind): RewriteTarget => (next === "body" ? next : next === "json" ? { json: { path: "", event: null } } : next === "header" ? { header: "" } : { query: "" })
  const setTarget = (index: number, next: RewriteTarget) => set({ targets: targets.map((item, i) => (i === index ? next : item)) })
  const setAction = (next: ActionKind, others?: Partial<RewriteEdit>) => {
    setUnread(undefined)
    // A header is a list of texts, not an object.
    set({ ...others, action: next === "merge" && on === "header" ? { merge: "" } : EMPTY[next] })
  }
  const setKind = (next: TargetKind) => setAction(next === "body" ? "replace_match" : "set", { targets: [blank(next)] })
  const record = on === "json" || on === "body"
  const kinds = record ? undefined : ["text" as const]
  const sources = document.rewrites.filter((item) => item.name !== name && {
    set_from: ["capture"], restore: ["replace", "set", "set_from"],
  }[kind as "set_from" | "restore"]?.includes(actionKind(rewriteEdit(item).action) ?? "")).map((item) => item.name)
  const from = source(action)
  const condition = useWhen(when)
  const wildcard = kind === "capture" && targetName(targets[0]!).split(".").includes("*")
  const problem = unread !== undefined ? say("json_wrong") : condition.wrong ? say("clause_wrong") : wildcard ? say("capture_wildcard")
    : kind === "capture" && targets.length > 1 ? say("capture_one")
    : kind === "insert" && targets.some((target) => !/(^|\.)\d+$/.test(targetName(target))) ? say("insert_position") : undefined
  const save = () => {
    const { when: _, body: filter, ...others } = value
    const content = { ...others, ...(condition.result && { when: condition.result }), ...(record && filter?.trim() && { body: filter }) }
    const next: RewriteRule = side === "request" ? { name, request: content } : { name, response: content }
    edit((current) => {
      const changed = { ...current, rewrites: original === null ? [...current.rewrites, next] : current.rewrites.map((item) => (item.name === original ? next : item)) }
      return include ? include(changed, name) : changed
    })
    if (original === null && everywhere) {
      editRules(edit, "rewrites", (rules) => [...rules, { id: freeId(document, "apply"), disabled: false, when: anyRequest(), then: [name] }])
    }
  }
  return (
    <Form title={say(original === null ? "rewrite_add" : "rewrite_edit")} onClose={onClose} onSave={save} problem={problem}>
      <div className="form-grid">
        <RadioEntries label={say("direction")} value={side} options={(["request", "response"] as const).map((item) => ({ value: item, label: say(`on_${item}`), hint: say(`on_${item}_hint`) }))}
          onChange={(next) => {
            setSide(next as "request" | "response")
            if (next === "response" && on === "query") setKind("json")
            else if (!actionsFor(on, next as "request" | "response").includes(kind)) setKind(on)
          }} />
        <RadioEntries label={say("target")} value={on} onChange={(next) => setKind(next as TargetKind)}
          options={TARGETS.filter((item) => item !== "query" || side === "request").map((item) => ({ value: item, label: say(`target_${item}`) }))} />
      </div>
      {on !== "body" && <div className="grid gap-3">
        {targets.map((target, index) => typeof target === "object" && <div key={index} className="flex items-start gap-2">
          <div className="grid min-w-0 flex-1 gap-3 sm:grid-flow-col sm:auto-cols-fr">
            {"json" in target && <>
              <TextField code required label={say("path")} hint={index ? undefined : say("path_hint")} placeholder="reasoning.effort" pattern="[^.]+(\.[^.]+)*" title={say("path_hint")}
                value={target.json.path} onChange={(path) => setTarget(index, { json: { ...target.json, path } })} />
              {side === "response" && <TextField code label={say("event")} hint={index ? undefined : say("event_hint")} value={target.json.event ?? ""}
                onChange={(event) => setTarget(index, { json: { ...target.json, event: event || null } })} />}
            </>}
            {"header" in target && <TextField code required label={say("header_name")} hint={side === "request" && !index ? say("forward_header_hint") : undefined} pattern="[A-Za-z0-9!#$%&'*+.^_`\|~\-]+" title={say("header_wrong")}
              value={target.header} onChange={(header) => setTarget(index, { header })} />}
            {"query" in target && <TextField code required label={say("query_name")} value={target.query} onChange={(query) => setTarget(index, { query })} />}
          </div>
          {targets.length > 1 && <IconButton className="mt-[22px]" icon={Trash2} label={say("target_remove", { name: targetName(target) || index + 1 })} onClick={() => set({ targets: targets.filter((_, i) => i !== index) })} />}
        </div>)}
        {kind !== "capture" && <Button className="policy-inline" onClick={() => set({ targets: [...targets, blank(on)] })}><Plus size={14} aria-hidden />{say("target_add")}</Button>}
      </div>}
      <div className="form-grid">
        <SelectField label={say("change")} hint={say(`change_${kind}_hint`)} value={kind} onChange={(next) => setAction(next as ActionKind)}
          options={actionsFor(on, side).map((item) => ({ value: item, label: say(`change_${item}`) }))} />
      </div>
      {typeof action === "object" && "set" in action && <ValueField key="set" label={say("new_value")} kinds={kinds} value={action.set} onChange={(next) => set({ action: { set: next } })} />}
      {typeof action === "object" && "replace" in action && <>
        <ValueField key="from" label={say("old_value")} kinds={kinds} value={action.replace.from} onChange={(next) => set({ action: { replace: { ...action.replace, from: next } } })} />
        <ValueField key="to" label={say("new_value")} kinds={kinds} value={action.replace.to} onChange={(next) => set({ action: { replace: { ...action.replace, to: next } } })} />
      </>}
      {typeof action === "object" && "replace_match" in action && <div className="form-grid">
        <TextField code required label={say("pattern")} value={action.replace_match.pattern} onChange={(pattern) => set({ action: { replace_match: { ...action.replace_match, pattern } } })} />
        <TextField code label={say("replacement")} hint={say("replacement_hint")} value={action.replace_match.with} onChange={(next) => set({ action: { replace_match: { ...action.replace_match, with: next } } })} />
      </div>}
      {typeof action === "object" && "merge" in action && (on === "header"
        ? <TextField code required label={say("new_value")} value={String(action.merge)} onChange={(merge) => set({ action: { merge } })} />
        : <JsonField object label={say("fields")} value={action.merge} unparsed={unread} onUnparsed={setUnread} onChange={(next) => {
            setUnread(undefined)
            set({ action: { merge: next as JsonValue } })
          }} />)}
      {typeof action === "object" && "json_patch" in action && <JsonField label={say("patch_steps")} hint={<code>{'[{"op": "remove", "path": "/user"}]'}</code>} value={action.json_patch} unparsed={unread} onUnparsed={setUnread}
        onChange={(next) => {
          setUnread(undefined)
          set({ action: { json_patch: next as JsonValue } })
        }} />}
      {typeof action === "object" && "system_text" in action && <>
        <Field label={say("system_text")}>
          {(field) => <textarea {...field} required rows={4} value={action.system_text.text} onChange={(event) => set({ action: { system_text: { ...action.system_text, text: event.target.value } } })} />}
        </Field>
        <div className="form-grid">
          <SelectField label={say("text_position")} value={action.system_text.position} options={TextPositionValues.map((item) => ({ value: item, label: say(`text_${item}`) }))}
            onChange={(position) => set({ action: { system_text: { ...action.system_text, position: position as TextPosition } } })} />
        </div>
      </>}
      {typeof action === "object" && "cache_breakpoint" in action && <div className="form-grid">
        <SelectField label={say("cache_target")} value={action.cache_breakpoint.target} options={CacheTargetValues.map((item) => ({ value: item, label: say(`cache_${item}`) }))}
          onChange={(target) => set({ action: { cache_breakpoint: { ...action.cache_breakpoint, target: target as CacheTarget } } })} />
        <TextField type="number" step={1} label={say("cache_index")} hint={say("cache_index_hint")} value={action.cache_breakpoint.index?.toString() ?? ""}
          onChange={(text) => set({ action: { cache_breakpoint: { ...action.cache_breakpoint, index: Number(text) || null } } })} />
        <SelectField label={say("cache_ttl")} value={action.cache_breakpoint.ttl ?? ""} options={[{ value: "", label: say("cache_ttl_default") }, ...["5m", "1h", "30m", "12h"].map((item) => ({ value: item, label: item }))]}
          onChange={(ttl) => set({ action: { cache_breakpoint: { ...action.cache_breakpoint, ttl: ttl || null } } })} />
      </div>}
      {typeof action === "object" && "insert" in action && <ValueField key="insert" label={say("new_value")} value={action.insert} onChange={(next) => set({ action: { insert: next } })} />}
      {(kind === "set_from" || kind === "restore") && <SelectField required label={say(`source_${kind}`)} value={from}
        options={[{ value: "", label: say("choose") }, ...[...new Set([...(from ? [from] : []), ...sources])].map((item) => ({ value: item, label: item }))]}
        onChange={(next) => set({ action: kind === "restore" ? { restore: next } : { set_from: next } })} />}
      <h3>{say("rewrite_when")}</h3>
      <When document={document} side={side} record={record} condition={condition} />
      {record && <TextField code label={say("body_filter")} hint={say("body_filter_hint")} value={body ?? ""} onChange={(next) => set({ body: next })} />}
      {original === null && !include && <Toggle label={say("everywhere")} hint={say("everywhere_hint")} checked={everywhere} onChange={setEverywhere} />}
      <IdField value={name} isNew={original === null} pattern="[A-Za-z0-9_]+" hint={say("id_letters")} onChange={setName}
        taken={document.rewrites.some((item) => item.name === name)} />
    </Form>
  )
}

/** The expression is written once on saving, and only if a condition was edited. */
function useWhen(when: string | undefined) {
  const [clauses, setClauses] = useState(() => (when === undefined ? [] : parseClauses(when)))
  const [text, setText] = useState(when ?? "")
  const [reworded, setReworded] = useState(false)
  return {
    text, clauses,
    write: (next: string) => {
      setText(next)
      setReworded(true)
    },
    set: (next: Clause[]) => {
      setClauses(next)
      setReworded(true)
    },
    wrong: !!clauses?.some(({ field }) => !/^[A-Za-z]\w*(\.\w+)+$/.test(field)),
    result: !reworded ? when : !clauses ? text.trim() || undefined : clauses.length ? formatClauses(clauses) : undefined,
  }
}

function When({ condition: { text, write, clauses, set }, ...props }: { document: ConfigDocument; side: "request" | "response"; record: boolean; condition: ReturnType<typeof useWhen> }) {
  const { say } = useText()
  if (clauses) return <Clauses {...props} value={clauses} onChange={set} />
  return (
    <>
      <Field label={say("expression")}>
        {(field) => <textarea {...field} className="code" rows={4} spellCheck={false} autoCapitalize="none" value={text} onChange={(event) => write(event.target.value)} />}
      </Field>
      <Button className="policy-inline" onClick={() => set([])}>{say("expression_clear")}</Button>
    </>
  )
}

/** One condition for all of these rewrites. */
export function ConditionForm({ document, rules, title, onSave, onClose }: {
  document: ConfigDocument
  rules: RewriteRule[]
  title: string
  onSave: (when: string | undefined) => void
  onClose: () => void
}) {
  const { say } = useText()
  const condition = useWhen(rules[0] && rewriteEdit(rules[0]).when)
  return (
    <Form title={title} onClose={onClose} problem={condition.wrong ? say("clause_wrong") : undefined} onSave={() => onSave(condition.result)}>
      <p className="hint">{say("group_when_hint", { count: rules.length })}</p>
      <When document={document} condition={condition} side={rules.every((rule) => "response" in rule) ? "response" : "request"}
        record={rules.every((rule) => rewriteEdit(rule).targets.every((target) => target === "body" || "json" in target))} />
    </Form>
  )
}

const OPERATORS: Record<string, "op_eq" | "op_ne" | "op_lt" | "op_le" | "op_gt" | "op_ge" | "op_match" | "op_has" | "op_missing"> = {
  "==": "op_eq", "!=": "op_ne", "<": "op_lt", "<=": "op_le", ">": "op_gt", ">=": "op_ge", "=~": "op_match", has: "op_has", "!has": "op_missing",
}

/** `record` fields exist only while a JSON body or event is edited. */
interface FieldRule { kind: "text" | "number" | "boolean" | "any"; response?: true; record?: true }
const FIELDS: Record<string, FieldRule> = {
  "request.model": { kind: "text" }, "request.operation": { kind: "text" }, "request.dialect": { kind: "text" }, "request.streaming": { kind: "boolean" },
  "request.transport": { kind: "text" }, "request.header_lines": { kind: "text" }, "model.id": { kind: "text" },
  "provider.id": { kind: "text" }, "provider.channel": { kind: "text" }, "credential.id": { kind: "text" }, "caller.user": { kind: "text" }, "caller.organization": { kind: "text" },
  "event.type": { kind: "text", response: true, record: true }, "response.status": { kind: "number", response: true }, "request.changed": { kind: "boolean", response: true },
}
/** Followed by a path or name. */
const PREFIXES: Record<string, FieldRule> = {
  "request.body": { kind: "any" }, "request.headers": { kind: "text" }, "response.body": { kind: "any", response: true, record: true }, "response.headers": { kind: "text", response: true },
  "caller.groups": { kind: "boolean" }, "model.groups": { kind: "boolean" }, "provider.groups": { kind: "boolean" }, "upstream.groups": { kind: "boolean" },
  changed: { kind: "boolean" }, original: { kind: "any" }, vars: { kind: "any" },
}
function splitField(field: string): { base: string; rest: string; rule: FieldRule } {
  const exact = FIELDS[field]
  if (exact) return { base: field, rest: "", rule: exact }
  const base = Object.keys(PREFIXES).find((prefix) => field.startsWith(`${prefix}.`))
  return base ? { base, rest: field.slice(base.length + 1), rule: PREFIXES[base]! } : { base: field, rest: "", rule: { kind: "any" } }
}
const comparisons = (value: Scalar) => ["==", "!=", ...(typeof value === "number" ? ["<", "<=", ">", ">="] : typeof value === "string" ? ["=~"] : [])]
const initial = (kind: FieldRule["kind"]): Scalar => (kind === "number" ? 200 : kind === "boolean" ? true : "")

function Clauses({ document, side, record, value, onChange }: { document: ConfigDocument; side: "request" | "response"; record: boolean; value: Clause[]; onChange: (value: Clause[]) => void }) {
  const { say, word } = useText()
  const { groups } = document.accounting.rules
  const set = (index: number, next: Partial<Clause>) => onChange(value.map((item, i) => (i === index ? { ...item, ...next } : item)))
  const names = Object.entries({ ...FIELDS, ...PREFIXES }).filter(([, rule]) => (side === "response" || !rule.response) && (record || !rule.record)).map(([name]) => name)
  const values: Record<string, string[]> = {
    "request.model": nativeModels(document), "model.id": publicModels(document), "request.transport": ["http", "websocket"], "request.operation": OPERATIONS, "request.dialect": ["openai", "openai_chat", "openai_responses", "claude", "gemini"],
    "provider.id": document.providers.map(({ id }) => id), "provider.channel": [...new Set(document.providers.map(({ channel }) => channel))],
    "credential.id": document.providers.flatMap(({ credentials }) => credentials.map(({ id }) => id)),
  }
  const ids = (list: { id: string }[]) => list.map(({ id }) => id)
  const rests: Record<string, string[]> = {
    "caller.groups": ids(groups.users), "model.groups": ids(groups.public_models), "provider.groups": ids(groups.providers), "upstream.groups": ids(groups.upstream_models),
    changed: document.rewrites.map(({ name }) => name), original: document.rewrites.map(({ name }) => name), vars: document.rewrites.map(({ name }) => name),
  }
  return (
    <div className="policy-clauses">
      {!value.length && <p className="hint">{say("clauses_none")}</p>}
      {value.map((clause, index) => {
        const { base, rest, rule } = splitField(clause.field.endsWith(".") ? `${clause.field}_` : clause.field)
        const typed = clause.field.endsWith(".") ? "" : rest
        const present = clause.op.endsWith("has")
        const operators = [...present ? comparisons(initial(rule.kind)) : comparisons(clause.value), "has", "!has"]
        return (
          <div key={index} role="group" aria-label={say("clause", { number: index + 1 })}>
            <SelectField label={say("field")} value={base} options={[...new Set([...names, base])].map((name) => ({ value: name, label: word(`field_${name.replaceAll(".", "_")}`, name) }))}
              onChange={(next) => {
                const found = FIELDS[next] ?? PREFIXES[next]!
                set(index, { field: next in PREFIXES ? `${next}.` : next, op: "==", value: initial(found.kind) })
              }} />
            {base in PREFIXES && <TextField code required label={say(`rest_${/headers$/.test(base) ? "header" : /body$/.test(base) ? "path" : "name"}`)} suggestions={rests[base]} value={typed}
              pattern="\w+(\.\w+)*" title={say("clause_wrong")} onChange={(next) => set(index, { field: `${base}.${/headers$/.test(base) ? next.toLowerCase().replaceAll("-", "_") : next}` })} />}
            <SelectField label={say("comparison")} value={clause.op} options={operators.map((op) => ({ value: op, label: say(OPERATORS[op]!) }))} onChange={(op) => set(index, { op, ...(op.endsWith("has") ? { value: null } : present && { value: initial(rule.kind) }) })} />
            {present ? <span /> : rule.kind === "text" && typeof clause.value === "string"
              ? <TextField code required label={say("value")} suggestions={values[base]} value={clause.value} onChange={(next) => set(index, { value: next })} />
              : <ValueField key={base} label={say("value")} value={clause.value as JsonValue} kinds={rule.kind === "any" ? ["text", "number", "boolean", "null"] : [rule.kind]}
                  onChange={(next) => set(index, { value: next as Scalar, ...(!comparisons(next as Scalar).includes(clause.op) && { op: "==" }) })} />}
            <IconButton icon={Trash2} label={say("clause_remove", { number: index + 1 })} onClick={() => onChange(value.filter((_, i) => i !== index))} />
          </div>
        )
      })}
      <Button onClick={() => onChange([...value, { field: "request.model", op: "==", value: "" }])}><Plus size={14} aria-hidden />{say("clause_add")}</Button>
    </div>
  )
}
