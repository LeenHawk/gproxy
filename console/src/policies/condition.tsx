import { useState } from "react"
import type { AccountScope, Condition, ConfigDocument, CredentialRef, Provider, Selector, UpstreamModel } from "@/api/types"
import { useOrganizations, useUsers } from "@/api/queries"
import { credentialName } from "@/lib/credentials"
import { spoken } from "@/lib/label"
import { upstreamModels } from "@/lib/model-routes"
import { SelectField, type Option } from "@/ui/controls"
import { namesOnly } from "./applies"
import { Kept, Picks } from "./fields"
import {
  hasExclusions, nothingSelected, OPERATIONS, publicModels, scopeEmpty, scopeIds, scopeMode, selectAll, selectorMode,
  ACCOUNT_OPERATIONS, scopeGiven, TOOL_OPERATIONS, usersGiven, type ScopeMode, type SelectorMode, type Within,
} from "./model"
import { useText } from "./text"

// For whom and for what a rule applies.

export type Part = keyof Condition
const PARTS: Part[] = ["scope", "users", "keys", "public_models", "operations", "providers", "upstream_models", "credentials"]

const upstreamKey = ({ provider, model }: UpstreamModel) => JSON.stringify([provider, model])
function upstreamOf(key: string): UpstreamModel {
  const [provider = "", model = ""] = JSON.parse(key) as string[]
  return { provider, model }
}

function namesOf(document: ConfigDocument) {
  const providers = [...document.providers, ...document.mcp_servers]
  const names = new Map(providers.map(({ id, name }) => [id, name || id]))
  const credentials = new Map(providers.flatMap(({ credentials }): Pick<CredentialRef, "id" | "label">[] => credentials).map((item) => [item.id, credentialName(item)]))
  const provider = (id: string) => names.get(id) ?? id
  return {
    provider,
    upstream: (item: UpstreamModel) => `${provider(item.provider)}: ${item.model}`,
    credential: (id: string) => credentials.get(id) ?? id,
  }
}

export function useOperation() {
  const { word } = useText()
  return (name: string) => word(`operation_${name}`, spoken(name))
}

/** The conditions of a rule as short phrases. Empty if it applies to everything. Within a `provider` or an organization its name goes without saying. */
export function useConditionText(document: ConfigDocument, provider?: Provider, within?: Within) {
  const { say } = useText()
  const operation = useOperation()
  const { groups } = document.accounting.rules
  const names: Partial<Record<Part, { id: string; name: string }[]>> = {
    users: groups.users, public_models: groups.public_models, providers: groups.providers, upstream_models: groups.upstream_models,
  }
  const usernames = new Map(useUsers().data?.map(({ id, username }) => [id, username]))
  const organizations = new Map(useOrganizations().data?.pages.flatMap((page) => page.items).map(({ id, name }) => [id, name]))
  const named = namesOf(document)

  const listed = <T,>(part: Part, ids: T[] | undefined, chosen: string[] | undefined, text: (id: T) => string) => [
    ...(ids ?? []).map(text),
    ...(chosen ?? []).map((id) => say("group_name", { name: names[part]?.find((group) => group.id === id)?.name || id })),
  ].join(", ") || say("nothing")
  const selector = <T,>(part: Part, value: Selector<T>, text: (id: T) => string): string[] => {
    const except = hasExclusions(value) ? listed(part, value.exclude.ids, value.exclude.groups, text) : ""
    if (selectorMode(value) !== "only") return except ? [say("phrase_except", { part: say(`part_${part}`), list: except })] : []
    const list = listed(part, value.ids, value.groups, text)
    return [say("phrase_only", { part: say(`part_${part}`), list }) + (except && ` (${say("without", { list: except })})`)]
  }
  const list = (part: Part, value: string[] | undefined, text = (id: string) => id) =>
    value ? [say("phrase_only", { part: say(`part_${part}`), list: value.map(text).join(", ") || say("nothing") })] : []

  const scope = (value: AccountScope): string[] => {
    const mode = scopeMode(value)
    return mode === "any" || scopeGiven(value, within) ? [] : [say(`scope_phrase_${mode}`, { list: scopeIds(value).map((id) => organizations.get(id) ?? id).join(", ") || say("nothing") })]
  }
  const users = (value: Selector) => (usersGiven(value, within) ? [] : selector("users", value, (id) => usernames.get(id) ?? id))
  return {
    scope,
    users,
    all: (when: Condition): string[] => PARTS.flatMap((part) => {
      switch (part) {
        case "scope": return scope(when.scope)
        case "users": return users(when.users)
        case "public_models": return selector(part, when.public_models, (id) => id)
        case "providers": return provider && namesOnly(when.providers, provider.id) ? [] : selector(part, when.providers, named.provider)
        case "upstream_models": return selector(part, when.upstream_models, (item) => (item.provider === provider?.id ? item.model : named.upstream(item)))
        case "operations": return list(part, when.operations, operation)
        case "credentials": return list(part, when.credentials, named.credential)
        default: return list(part, when[part])
      }
    }),
  }
}

export function ScopeField({ value, onChange, modes = ["any", "personal", "only", "except"] }: {
  value: AccountScope
  onChange: (value: AccountScope) => void
  modes?: ScopeMode[]
}) {
  const { say } = useText()
  const organizations = useOrganizations().data?.pages.flatMap((page) => page.items) ?? []
  const mode = scopeMode(value)
  return (
    <div className="policy-part">
      <SelectField label={say("part_scope")} value={mode} options={modes.map((item) => ({ value: item, label: say(`scope_${item}`) }))}
        onChange={(next) => onChange(next === "only" ? { only: [] } : next === "except" ? { except: [] } : next as "any" | "personal")} />
      {typeof value !== "string" && <Picks label={say("organizations")} free={say("organization_id")} value={scopeIds(value)}
        error={scopeEmpty(value) ? say("choose_one") : undefined}
        options={organizations.map(({ id, name }) => ({ value: id, label: name || id }))}
        onChange={(ids) => onChange("only" in value ? { only: ids } : { except: ids })} />}
    </div>
  )
}

/** All, only some, or all but some. Groups and single objects are in one list. */
export function SelectorField<T>({ part, value, onChange, options, groups, toKey, fromKey, nameOf = toKey, free }: {
  part: "users" | "public_models" | "providers" | "upstream_models"
  value: Selector<T>
  onChange: (value: Selector<T>) => void
  options: Option[]
  groups: { id: string; name: string }[]
  toKey: (id: T) => string
  fromKey: (key: string) => T
  /** For what is not offered any more. */
  nameOf?: (id: T) => string
  free?: string
}) {
  const { say } = useText()
  // Kept here because "all except" nothing reads back as "all".
  const [mode, setMode] = useState(() => selectorMode(value))
  const side = mode === "only" ? { ids: value.ids ?? [], groups: value.groups ?? [] } : value.exclude
  // IDs may contain any character, so the two kinds are told apart by a prefix.
  const chosen = [...side.groups.map((id) => `g:${id}`), ...side.ids.map((id) => `i:${toKey(id)}`)]
  const set = (picked: string[]) => {
    const of = (kind: string) => picked.filter((key) => key.startsWith(kind)).map((key) => key.slice(2))
    const [ids, chosenGroups] = [of("i:").map(fromKey), of("g:")]
    onChange(mode === "only"
      ? { ids, ...(chosenGroups.length && { groups: chosenGroups }), exclude: value.exclude }
      : { exclude: { ids, groups: chosenGroups } })
  }
  const listed = [
    ...groups.map(({ id, name }) => ({ value: `g:${id}`, label: say("group_name", { name: name || id }) })),
    ...options.map((option) => ({ value: `i:${option.value}`, label: option.label })),
    // Not configured any more, but still part of the rule.
    ...side.ids.map(toKey).filter((key) => !options.some((option) => option.value === key))
      .map((key) => ({ value: `i:${key}`, label: nameOf(fromKey(key)) })),
  ]
  const unknownGroups = side.groups.filter((id) => !groups.some((group) => group.id === id)).map((id) => ({ value: `g:${id}`, label: say("group_name", { name: id }) }))
  return (
    <div className="policy-part">
      <SelectField label={say(`part_${part}`)} value={mode}
        options={(["all", "only", "except"] as const).map((item) => ({ value: item, label: say(`mode_${item}`) }))}
        onChange={(next) => {
          setMode(next as SelectorMode)
          onChange(next === "only" ? { ...selectAll<T>(), ids: [] } : selectAll<T>())
        }} />
      {mode !== "all" && <Picks label={say(mode === "only" ? "pick_only" : "pick_except", { part: say(`part_${part}`) })}
        error={nothingSelected(value) ? say("choose_one") : undefined}
        options={[...listed, ...unknownGroups]} free={free} fromFree={(text) => `i:${text}`} value={chosen} onChange={set} />}
      {mode === "only" && hasExclusions(value) && <p className="hint">{say("exclusions_kept", { list: [...value.exclude.groups, ...value.exclude.ids.map(nameOf)].join(", ") })}</p>}
    </div>
  )
}

const same = (id: string) => id

export function UsersField({ document, value, onChange }: { document: ConfigDocument; value: Selector; onChange: (value: Selector) => void }) {
  const { say } = useText()
  const users = useUsers().data ?? []
  return <SelectorField part="users" value={value} onChange={onChange} options={users.map(({ id, username }) => ({ value: id, label: username }))} free={say("user_id")}
    groups={document.accounting.rules.groups.users} toKey={same} fromKey={same} />
}

function ListField({ part, value, onChange, options, free }: {
  part: "keys" | "operations" | "credentials"
  value: string[] | undefined
  onChange: (value: string[] | undefined) => void
  options: Option[]
  free?: string
}) {
  const { say } = useText()
  return (
    <div className="policy-part">
      <SelectField label={say(`part_${part}`)} value={value ? "only" : "all"} onChange={(next) => onChange(next === "only" ? [] : undefined)}
        options={(["all", "only"] as const).map((item) => ({ value: item, label: say(`mode_${item}`) }))} />
      {value && <Picks label={say("pick_only", { part: say(`part_${part}`) })} error={!value.length ? say("choose_one") : undefined}
        value={value} options={options} free={free} onChange={onChange} />}
    </div>
  )
}

export function ConditionFields({ document, provider, within, value, onChange, parts: possible, scopes, tools, access }: {
  document: ConfigDocument
  /** Offers only what this provider has. The rule is already bound to it. */
  provider?: Provider
  /** Hides whom a rule is for if it is for this organization or user alone. */
  within?: Within
  value: Condition
  onChange: (value: Condition) => void
  /** What this kind of rule can depend on. */
  parts: Part[]
  scopes?: ScopeMode[]
  /** Decides what a caller may do, not what a call costs or becomes. */
  access?: boolean
  /** Offers MCP servers too, with these tools of theirs. */
  tools?: UpstreamModel[]
}) {
  const { say } = useText()
  const operation = useOperation()
  const describe = useConditionText(document, undefined, within)
  // Decided once, so that the field does not go away while a choice is made.
  const [given] = useState(() => usersGiven(value.users, within))
  // Organizations do not learn what the platform has upstream.
  const parts = possible.filter((part) => (part === "scope" ? !within?.own && !scopeGiven(value.scope, within) : part === "users" ? !given
    : !within?.own || (part !== "providers" && part !== "upstream_models" && part !== "credentials")))
  const { groups } = document.accounting.rules
  const named = namesOf(document)
  const set = (next: Partial<Condition>) => onChange({ ...value, ...next })
  const setList = (part: "keys" | "operations" | "credentials", next: string[] | undefined) => {
    const { [part]: _, ...others } = value
    onChange(next ? { ...others, [part]: next } : others)
  }
  const others = { ...value, ...(provider && { providers: selectAll() }) }
  for (const part of parts) {
    if (part === "scope") others.scope = "any"
    else if (part === "keys" || part === "operations" || part === "credentials") delete others[part]
    else if (part === "upstream_models") others.upstream_models = selectAll()
    else others[part] = selectAll()
  }
  const providers = provider ? [provider] : document.providers
  const servers = tools && !provider ? document.mcp_servers : []
  const upstream = [...providers.flatMap((item) => upstreamModels(item).map((model) => ({ provider: item.id, model }))), ...tools ?? []]
  const operations = [...OPERATIONS, ...(tools ? TOOL_OPERATIONS : []), ...(access ? ACCOUNT_OPERATIONS : [])]
  return (
    <>
      <div className="form-grid">
        {parts.map((part) => {
          switch (part) {
            case "scope": return <ScopeField key={part} value={value.scope} modes={scopes} onChange={(scope) => set({ scope })} />
            case "users": return <UsersField key={part} document={document} value={value.users} onChange={(users) => set({ users })} />
            case "public_models": return <SelectorField key={part} part={part} value={value.public_models} groups={groups.public_models} toKey={same} fromKey={same}
              options={publicModels({ ...document, providers }).map((id) => ({ value: id, label: id }))} onChange={(next) => set({ public_models: next })} />
            case "providers": return <SelectorField key={part} part={part} value={value.providers} groups={groups.providers} toKey={same} fromKey={same}
              options={[...document.providers, ...servers].map(({ id, name }) => ({ value: id, label: name || id }))} onChange={(next) => set({ providers: next })} />
            case "upstream_models": return <SelectorField key={part} part={part} value={value.upstream_models} toKey={upstreamKey} fromKey={upstreamOf} nameOf={named.upstream}
              groups={provider ? groups.upstream_models.filter(({ members }) => members.some((item) => item.provider === provider.id)) : groups.upstream_models}
              options={upstream.map((item) => ({ value: upstreamKey(item), label: provider ? item.model : named.upstream(item) }))} onChange={(next) => set({ upstream_models: next })} />
            case "operations": return <ListField key={part} part={part} value={value.operations} free={say("operation_id")}
              options={operations.map((id) => ({ value: id, label: operation(id) }))} onChange={(next) => setList(part, next)} />
            case "keys": return <ListField key={part} part={part} value={value.keys} free={say("key_id")} options={[]} onChange={(next) => setList(part, next)} />
            case "credentials": return <ListField key={part} part={part} value={value.credentials}
              options={[...providers, ...servers].flatMap(({ credentials }): Pick<CredentialRef, "id" | "label">[] => credentials).map((item) => ({ value: item.id, label: credentialName(item) }))} onChange={(next) => setList(part, next)} />
          }
        })}
      </div>
      <Kept items={describe.all(others)} />
    </>
  )
}
