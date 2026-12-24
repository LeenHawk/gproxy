import { useState } from "react"
import type { ConfigDocument, Effect, ManagementAction, ManagementCondition, PolicyRules, Resources } from "@/api/types"
import { EffectValues, ManagementActionValues } from "@/api/generated"
import { spoken } from "@/lib/label"
import type { Edit } from "@/lib/draft"
import { NumberField, SelectField } from "@/ui/controls"
import { FieldSet, ListEntries, RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { Status } from "@/ui/status"
import { ConditionFields, ScopeField, useConditionText, UsersField } from "./condition"
import { AddButton, Form, IdField, Kept, Notice, Picks, Rows, type Row } from "./fields"
import { anyRequest, editRules, freeId, idTaken, neverMatches, nothingSelected, put, scopeEmpty, selectAll } from "./model"
import { useText } from "./text"

type CallRule = PolicyRules["permissions"][number]
type ManageRule = PolicyRules["management"][number]
interface Props { document: ConfigDocument; edit: Edit }

/** The order of evaluation: the highest priority first, and denials before permissions. */
function inOrder<T extends { then: { effect: Effect; priority: number } }>(rules: T[]): T[] {
  return [...rules].sort((a, b) => b.then.priority - a.then.priority || Number(a.then.effect === "allow") - Number(b.then.effect === "allow"))
}

function EffectText({ effect }: { effect: Effect }) {
  const { say } = useText()
  return <Status tone={effect === "allow" ? "clear" : "fault"}>{say(`effect_${effect}`)}</Status>
}

function EffectFields({ value, onChange }: { value: CallRule["then"]; onChange: (value: CallRule["then"]) => void }) {
  const { say } = useText()
  return (
    <div className="form-grid">
      <RadioEntries label={say("effect")} value={value.effect} onChange={(effect) => onChange({ ...value, effect: effect as Effect })}
        options={EffectValues.map((effect) => ({ value: effect, label: say(`effect_${effect}`) }))} />
      <NumberField required label={say("priority")} hint={say("priority_hint")} min={-1_000_000} max={1_000_000} value={value.priority}
        onChange={(priority) => priority !== null && onChange({ ...value, priority })} />
    </div>
  )
}

export function Permissions({ document, edit }: Props) {
  const { say } = useText()
  const describe = useConditionText(document)
  const [editing, setEditing] = useState<{ rule: CallRule; isNew: boolean } | null>(null)
  const { permissions, visibility, ceilings, delegations } = document.accounting.rules
  const rows = inOrder(permissions).map((rule): Row => ({
    id: rule.id,
    title: <EffectText effect={rule.then.effect} />,
    details: [describe.all(rule.when).join(" · ") || say("every_request"), ...(rule.then.priority ? [say("priority_is", { priority: rule.then.priority })] : [])],
    notes: neverMatches(rule.when) ? [say("never_matches")] : [],
    disabled: rule.disabled,
    managedBy: rule.managed_by,
    edit: rule.managed_by ? undefined : () => setEditing({ rule, isNew: false }),
    items: rule.managed_by ? [] : [{
      label: say(rule.disabled ? "enable" : "disable"),
      onSelect: () => editRules(edit, "permissions", (rules) => put(rules, { ...rule, disabled: !rule.disabled })),
    }],
    remove: rule.managed_by ? undefined : {
      body: say(rule.then.effect === "allow" ? "permission_delete_allow" : "permission_delete_deny"),
      run: () => editRules(edit, "permissions", (rules) => rules.filter(({ id }) => id !== rule.id)),
    },
  }))
  const restricted = [visibility.public_models, visibility.providers, visibility.credentials].flatMap(Object.keys)
  const kept = [
    ...(restricted.length ? [say("restricted_objects", { list: restricted.join(", ") })] : []),
    ...(Object.keys(ceilings).length ? [say("key_policies", { list: Object.keys(ceilings).join(", ") })] : []),
    ...(delegations.length ? [say("delegations", { list: delegations.map(({ organization }) => organization).join(", ") })] : []),
  ]
  return (
    <Section title={say("permissions")} note={say("permissions_note")} tools={<AddButton onClick={() => setEditing({
      isNew: true, rule: { id: freeId(document, "access"), disabled: false, when: anyRequest(), then: { effect: "allow", priority: 0 } },
    })}>{say("permission_add")}</AddButton>}>
      {!permissions.some(({ disabled, then }) => !disabled && then.effect === "allow") && <Notice tone="fault">{say("permissions_none")}</Notice>}
      <Rows numbered label={say("permissions")} rows={rows} />
      <Kept items={kept} />
      {editing && <PermissionForm {...editing} document={document} edit={edit} onClose={() => setEditing(null)} />}
    </Section>
  )
}

function PermissionForm({ document, edit, rule, isNew, onClose }: Props & { rule: CallRule; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const problem = neverMatches(value.when) ? say("choose_missing") : undefined
  return (
    <Form title={say(isNew ? "permission_add" : "permission_edit")} onClose={onClose} problem={problem}
      onSave={() => editRules(edit, "permissions", (rules) => put(rules, value))}>
      <EffectFields value={value.then} onChange={(then) => setValue({ ...value, then })} />
      <ConditionFields document={document} value={value.when} onChange={(when) => setValue({ ...value, when })}
        parts={["scope", "users", "public_models", "providers", "operations", "upstream_models"]} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}

const resourceMode = (resources: Resources) => (typeof resources === "string" ? resources : "organizations")

export function Management({ document, edit }: Props) {
  const { say, word } = useText()
  const describe = useConditionText(document)
  const [editing, setEditing] = useState<{ rule: ManageRule; isNew: boolean } | null>(null)
  const { management } = document.accounting.rules
  const action = (name: string) => word(`action_${name}`, spoken(name))
  const covers = ({ actions, resources, ids }: ManagementCondition) => [
    actions.length === ManagementActionValues.length ? say("every_action") : actions.map(action).join(", ") || say("nothing"),
    typeof resources === "string" ? say(`resources_${resources}`) : say("resources_list", { list: resources.organizations.join(", ") }),
    ...(ids ? [say("resource_ids", { list: ids.join(", ") })] : []),
  ]
  const admins = management.filter(({ disabled, then, when }) => !disabled && then.effect === "allow" && when.actions.includes("manage_configuration"))
  const rows = inOrder(management).map((rule): Row => {
    const onlyAdmin = admins.length === 1 && admins[0] === rule
    return {
      id: rule.id,
      title: <EffectText effect={rule.then.effect} />,
      details: [[...describe.scope(rule.when.scope), ...describe.users(rule.when.users)].join(" · ") || say("every_user"), covers(rule.when).join(" · "),
        ...(rule.then.priority ? [say("priority_is", { priority: rule.then.priority })] : [])],
      disabled: rule.disabled,
      managedBy: rule.managed_by,
      edit: rule.managed_by ? undefined : () => setEditing({ rule, isNew: false }),
      items: rule.managed_by ? [] : [{
        label: say(rule.disabled ? "enable" : "disable"),
        disabled: onlyAdmin,
        onSelect: () => editRules(edit, "management", (rules) => put(rules, { ...rule, disabled: !rule.disabled })),
      }],
      remove: rule.managed_by ? undefined : {
        body: say("management_delete"),
        blocked: onlyAdmin ? say("management_last") : undefined,
        run: () => editRules(edit, "management", (rules) => rules.filter(({ id }) => id !== rule.id)),
      },
    }
  })
  return (
    <Section title={say("management")} note={say("management_note")} tools={<AddButton onClick={() => setEditing({
      isNew: true,
      rule: {
        id: freeId(document, "manage"), disabled: false, then: { effect: "allow", priority: 0 },
        when: { scope: "any", users: { ...selectAll(), ids: [] }, actions: ["view_configuration", "view_usage"], resources: "all" },
      },
    })}>{say("management_add")}</AddButton>}>
      <Rows numbered label={say("management")} rows={rows} />
      {editing && <ManagementForm {...editing} document={document} edit={edit} onClose={() => setEditing(null)}
        onlyAdmin={admins.length === 1 && admins[0]?.id === editing.rule.id} />}
    </Section>
  )
}

function ManagementForm({ document, edit, rule, isNew, onlyAdmin, onClose }: Props & { rule: ManageRule; isNew: boolean; onlyAdmin: boolean; onClose: () => void }) {
  const { say, word } = useText()
  const [value, setValue] = useState(rule)
  const { when } = value
  const setWhen = (next: Partial<ManagementCondition>) => setValue({ ...value, when: { ...when, ...next } })
  const noOrganization = typeof when.resources !== "string" && !when.resources.organizations.length
  const losesAccess = onlyAdmin && (value.then.effect !== "allow" || !when.actions.includes("manage_configuration"))
  const missing = scopeEmpty(when.scope) || nothingSelected(when.users) || !when.actions.length || noOrganization
  const problem = losesAccess ? say("management_last") : missing ? say("choose_missing") : undefined
  return (
    <Form title={say(isNew ? "management_add" : "management_edit")} onClose={onClose} problem={problem}
      onSave={() => editRules(edit, "management", (rules) => put(rules, value))}>
      <EffectFields value={value.then} onChange={(then) => setValue({ ...value, then })} />
      <div className="form-grid">
        <UsersField document={document} value={when.users} onChange={(users) => setWhen({ users })} />
        <ScopeField value={when.scope} onChange={(scope) => setWhen({ scope })} />
        <div className="policy-part">
          <SelectField label={say("resources")} value={resourceMode(when.resources)} onChange={(next) => setWhen({ resources: next === "organizations" ? { organizations: [] } : next as "own" | "organization" | "all" })}
            options={(["all", "organization", "own", "organizations"] as const).map((item) => ({ value: item, label: say(`resources_${item}`) }))} />
          {typeof when.resources !== "string" && <FieldSet label={say("organizations")} error={noOrganization ? say("choose_one") : undefined}>
            <ListEntries label={say("organizations")} value={when.resources.organizations} onChange={(next) => setWhen({ resources: { organizations: next ?? [] } })} />
          </FieldSet>}
        </div>
      </div>
      <Picks label={say("actions")} value={when.actions} error={when.actions.length ? undefined : say("choose_one")}
        options={ManagementActionValues.map((name) => ({ value: name, label: word(`action_${name}`, spoken(name)) }))}
        onChange={(actions) => setWhen({ actions: actions as ManagementAction[] })} />
      <Kept items={when.ids ? [say("resource_ids", { list: when.ids.join(", ") })] : []} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}
