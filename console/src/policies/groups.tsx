import { useState } from "react"
import type { ConfigDocument, GroupConfig } from "@/api/types"
import { useUsers } from "@/api/queries"
import type { Edit } from "@/lib/draft"
import { TextField } from "@/ui/controls"
import { Section } from "@/ui/page"
import { AddButton, Form, IdField, Picks, Rows, type Row } from "./fields"
import { editAccounting, put } from "./model"
import { useText } from "./text"

type UserGroup = GroupConfig["users"][number]
interface Props { document: ConfigDocument; edit: Edit }

const editGroups = (edit: Edit, change: (groups: UserGroup[]) => UserGroup[]) =>
  editAccounting(edit, ({ rules }) => ({ rules: { ...rules, groups: { ...rules.groups, users: change(rules.groups.users) } } }))

/** Whether anything in the document selects users by this group. */
function isUsed(value: unknown, id: string): boolean {
  if (typeof value !== "object" || value === null) return false
  if (Array.isArray(value)) return value.some((item) => isUsed(item, id))
  const { users } = value as { users?: { groups?: string[]; exclude?: { groups?: string[] } } }
  return !!users?.groups?.includes(id) || !!users?.exclude?.groups?.includes(id) || Object.values(value).some((item) => isUsed(item, id))
}

export function UserGroupList({ document, edit }: Props) {
  const { say } = useText()
  const [editing, setEditing] = useState<{ group: UserGroup; isNew: boolean } | null>(null)
  const { users } = document.accounting.rules.groups
  const free = () => {
    let number = 1
    while (users.some(({ id }) => id === `group-${number}`)) number += 1
    return `group-${number}`
  }
  const rows = users.map((group): Row => ({
    id: group.id,
    title: group.name || group.id,
    details: [group.members.join(", ") || say("group_empty")],
    edit: () => setEditing({ group, isNew: false }),
    items: [],
    remove: {
      body: say("group_delete"),
      blocked: isUsed(document.accounting, group.id) ? say("group_used") : undefined,
      run: () => editGroups(edit, (groups) => groups.filter(({ id }) => id !== group.id)),
    },
  }))
  return (
    <Section title={say("user_groups")} note={say("user_groups_note")}
      tools={<AddButton onClick={() => setEditing({ isNew: true, group: { id: free(), name: "", description: "", members: [] } })}>{say("group_add")}</AddButton>}>
      {rows.length ? <Rows label={say("user_groups")} rows={rows} /> : <p className="hint">{say("user_groups_none")}</p>}
      {editing && <GroupForm {...editing} taken={users} edit={edit} onClose={() => setEditing(null)} />}
    </Section>
  )
}

function GroupForm({ group, isNew, taken, edit, onClose }: { group: UserGroup; isNew: boolean; taken: UserGroup[]; edit: Edit; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(group)
  const users = useUsers().data ?? []
  const listed = users.map(({ id, username }) => ({ value: id, label: username }))
  const others = value.members.filter((id) => !users.some((user) => user.id === id)).map((id) => ({ value: id, label: id }))
  return (
    <Form title={say(isNew ? "group_add" : "group_edit")} onClose={onClose} onSave={() => editGroups(edit, (groups) => put(groups, value))}>
      <TextField required label={say("group_title")} value={value.name} onChange={(name) => setValue({ ...value, name })} />
      <Picks label={say("group_members")} value={value.members} options={[...listed, ...others]} free={say("user_id")}
        onChange={(members) => setValue({ ...value, members })} />
      <IdField value={value.id} isNew={isNew} taken={taken.some(({ id }) => id === value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}
