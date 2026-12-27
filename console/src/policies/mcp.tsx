import { Power, PowerOff } from "lucide-react"
import { useState } from "react"
import type { ConfigDocument, McpServer } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Button } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { useConditionText } from "./condition"
import { AddButton, Rows, type Row } from "./fields"
import { anyRequest, editRules, freeId, neverMatches, put, selectAll, TOOL_OPERATIONS } from "./model"
import { EffectText, inOrder, PermissionForm, type CallRule } from "./permissions"
import { useText } from "./text"
import { AudienceForm, editVisibility } from "./visibility"

export interface McpAccessProps {
  document: ConfigDocument
  edit: Edit
  readOnly: boolean
  server: McpServer
  /** The names of its tools, as far as they are known. */
  tools: string[]
}

/** Rules that say something about tools, apart from those that hold for every request. */
const concerns = ({ when }: CallRule, id: string) =>
  !!when.providers.ids?.includes(id) || when.providers.exclude.ids.includes(id)
  || !!when.upstream_models.ids?.some(({ provider }) => provider === id) || when.upstream_models.exclude.ids.some(({ provider }) => provider === id)
  || (!when.providers.ids && !when.upstream_models.ids && !!when.operations?.some((name) => TOOL_OPERATIONS.includes(name)))

export function McpAccess({ document, edit, readOnly, server, tools }: McpAccessProps) {
  const { say } = useText()
  const describe = useConditionText(document)
  const [choosing, setChoosing] = useState(false)
  const [lifting, setLifting] = useState(false)
  const [editing, setEditing] = useState<{ rule: CallRule; isNew: boolean } | null>(null)
  const { permissions, visibility } = document.accounting.rules
  const audience = Object.hasOwn(visibility.providers, server.id) ? visibility.providers[server.id] : undefined
  const name = server.name || server.id
  const who = audience && [...describe.scope(audience.scope), ...describe.users(audience.users)].join(" · ")
  const rows = inOrder(permissions.filter((rule) => concerns(rule, server.id))).map((rule): Row => ({
    id: rule.id,
    title: <EffectText effect={rule.then.effect} />,
    details: [describe.all(rule.when).join(" · "), ...(rule.then.priority ? [say("priority_is", { priority: rule.then.priority })] : [])],
    notes: neverMatches(rule.when) ? [say("never_matches")] : [],
    disabled: rule.disabled,
    managedBy: rule.managed_by,
    edit: rule.managed_by ? undefined : () => setEditing({ rule, isNew: false }),
    items: rule.managed_by ? [] : [{
      icon: rule.disabled ? Power : PowerOff,
      label: say(rule.disabled ? "enable" : "disable"),
      onSelect: () => editRules(edit, "permissions", (rules) => put(rules, { ...rule, disabled: !rule.disabled })),
    }],
    remove: rule.managed_by ? undefined : {
      body: say(rule.then.effect === "allow" ? "permission_delete_allow" : "permission_delete_deny"),
      run: () => editRules(edit, "permissions", (rules) => rules.filter(({ id }) => id !== rule.id)),
    },
  }))
  const highest = Math.max(0, ...permissions.map(({ then }) => then.priority))
  return (
    <fieldset className="plain grid gap-10" disabled={readOnly}>
      <Section title={say("mcp_who")} tools={<>
        {audience && <Button onClick={() => setLifting(true)}>{say("visibility_lift")}</Button>}
        <Button onClick={() => setChoosing(true)}>{say("mcp_choose")}</Button>
      </>}>
        <p>{audience ? who || say("visibility_open") : say("mcp_everyone")}</p>
      </Section>
      <Section title={say("mcp_rules")} note={say("mcp_rules_note")} tools={
        <AddButton onClick={() => setEditing({
          isNew: true,
          rule: {
            id: freeId(document, "tools"), disabled: false, then: { effect: "deny", priority: highest + 1 },
            when: { ...anyRequest(), providers: { ...selectAll(), ids: [server.id] } },
          },
        })}>{say("permission_add")}</AddButton>
      }>
        {rows.length ? <Rows numbered label={say("mcp_rules")} rows={rows} /> : <p className="hint">{say("mcp_rules_none")}</p>}
      </Section>
      {choosing && <AudienceForm document={document} edit={edit} onClose={() => setChoosing(false)}
        entry={{ kind: "providers", id: server.id, name, audience: audience ?? { scope: "any", users: selectAll() } }} />}
      {lifting && <Confirm danger title={say("visibility_lift_title", { name })} action={say("visibility_lift")} onClose={() => setLifting(false)}
        run={() => Promise.resolve(editVisibility(edit, "providers", ({ [server.id]: _, ...others }) => others))}>
        <p>{say("visibility_lift_body")}</p>
      </Confirm>}
      {editing && <PermissionForm {...editing} document={document} edit={edit} tools={tools.map((model) => ({ provider: server.id, model }))} onClose={() => setEditing(null)} />}
    </fieldset>
  )
}
