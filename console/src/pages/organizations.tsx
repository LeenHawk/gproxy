import { Plus } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { request } from "@/api/client"
import { useAccount, useAction, useMembers, useOrganizations } from "@/api/queries"
import { ROLES, type Member, type Organization, type Role } from "@/api/types"
import { to } from "@/lib/router"
import { Button, Link, Menu, SelectField, TextField } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

export function OrganizationsPage() {
  const { t } = useTranslation()
  const result = useOrganizations()
  const [creating, setCreating] = useState(false)
  const columns: Column<Organization>[] = [
    { id: "name", label: t("organizations.name"), primary: true, sort: (item) => item.name, cell: (item) => <Link to={to("organizations", item.id)}>{item.name}</Link> },
    { id: "id", label: "ID", cell: (item) => <code>{item.id}</code>, sort: (item) => item.id },
    {
      id: "state", label: t("providers.state"), aside: true,
      cell: (item) => (item.enabled ? t("state.enabled") : <Status tone="idle">{t("state.disabled")}</Status>),
    },
  ]
  return (
    <Page title={t("nav.organizations")} note={t("organizations.note")} tools={
      <Button variant="primary" onClick={() => setCreating(true)}><Plus size={16} aria-hidden />{t("organizations.create")}</Button>
    }>
      <Loaded result={result} permission="manage_organizations">
        {(data) => {
          const items = data.pages.flatMap((page) => page.items)
          return items.length
            ? <Table label={t("nav.organizations")} columns={columns} rows={items} rowKey={(item) => item.id} busy={result.isFetchingNextPage}
                more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
            : <Empty title={t("organizations.empty")}><p>{t("organizations.emptyBody")}</p></Empty>
        }}
      </Loaded>
      <UserAccess />
      {creating && <CreateOrganization onClose={() => setCreating(false)} />}
    </Page>
  )
}

function CreateOrganization({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const me = useAccount().data?.account.user_id
  const [name, setName] = useState("")
  const [id, setId] = useState("")
  const [owner, setOwner] = useState<string | null>(null)
  const create = useAction((body: { id: string; name: string; owner_id: string }) =>
    request<void>("POST", "/organizations", { body }), ["organizations", "account"])
  const { busy, error, submit } = useSubmit(
    () => create.mutateAsync({ id: id.trim(), name: name.trim(), owner_id: (owner ?? me ?? "").trim() }),
    () => {
      toast(t("organizations.created", { name }))
      onClose()
    },
  )
  return (
    <Dialog title={t("organizations.create")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("organizations.create")}</Button>
    </>}>
      <TextField required label={t("organizations.name")} value={name} onChange={setName} />
      <TextField code required label="ID" hint={t("organizations.idHint")} value={id} onChange={setId} />
      <TextField code required label={t("organizations.owner")} hint={t("organizations.ownerHint")} value={owner ?? me ?? ""} onChange={setOwner} />
      <ErrorText error={error} />
    </Dialog>
  )
}

/** Users come from the host and cannot be listed, only switched by ID. */
function UserAccess() {
  const { t } = useTranslation()
  const [id, setId] = useState("")
  const [disabling, setDisabling] = useState(false)
  const user = id.trim()
  const change = useAction((enabled: boolean) =>
    request<void>("PUT", `/operator/users/${encodeURIComponent(user)}/enabled`, { body: { enabled } }), [])
  return (
    <Section title={t("users.title")} note={t("users.note")}>
      <form className="inline-form" onSubmit={(event) => {
        event.preventDefault()
        change.mutate(true, { onSuccess: () => toast(t("users.enabled", { user })) })
      }}>
        <TextField code required label={t("filter.user_id")} value={id} onChange={setId} />
        <Button type="submit" busy={change.isPending}>{t("users.enable")}</Button>
        <Button variant="danger" disabled={!user} onClick={() => setDisabling(true)}>{t("users.disable")}</Button>
      </form>
      {!disabling && <ErrorText error={change.error} />}
      {disabling && (
        <Confirm danger title={t("users.disableTitle", { user })} action={t("users.disable")} onClose={() => {
          change.reset()
          setDisabling(false)
        }} run={async () => {
          await change.mutateAsync(false)
          toast(t("users.disabled", { user }))
        }}>
          <p>{t("users.disableBody")}</p>
        </Confirm>
      )}
    </Section>
  )
}

type Action = { kind: "rename" } | { kind: "disable" } | { kind: "add" } | { kind: "remove"; user: string }

export function OrganizationPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const organizations = useOrganizations()
  const members = useMembers(id)
  const [action, setAction] = useState<Action | null>(null)
  const item = organizations.data?.pages.flatMap((page) => page.items).find((entry) => entry.id === id)
  const path = `/organizations/${encodeURIComponent(id)}`
  const enable = useAction((enabled: boolean) => request<void>("PUT", `${path}/enabled`, { body: enabled }), ["organizations", "account"])
  const setRole = useAction(({ user, role }: { user: string; role: Role }) =>
    request<void>("PUT", `${path}/members/${encodeURIComponent(user)}`, { body: role }), ["members", "account"])
  const remove = useAction((user: string) => request<void>("DELETE", `${path}/members/${encodeURIComponent(user)}`), ["members", "account"])
  const close = () => setAction(null)
  const columns: Column<Member>[] = [
    { id: "user", label: t("filter.user_id"), primary: true, cell: (member) => member.user_id, sort: (member) => member.user_id },
    {
      id: "role", label: t("organizations.role"), sort: (member) => ROLES.indexOf(member.role),
      cell: (member) => (
        <select aria-label={t("organizations.roleOf", { user: member.user_id })} value={member.role} disabled={setRole.isPending}
          onChange={(event) => setRole.mutate({ user: member.user_id, role: event.target.value as Role })}>
          {ROLES.map((role) => <option key={role} value={role}>{t(`role.${role}`)}</option>)}
        </select>
      ),
    },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (member) => <Menu label={t("organizations.memberActions", { user: member.user_id })} items={[
        { label: t("organizations.remove"), danger: true, onSelect: () => setAction({ kind: "remove", user: member.user_id }) },
      ]} />,
    },
  ]
  const back = { to: "/organizations", label: t("nav.organizations") }
  if (organizations.data && !organizations.hasNextPage && !item) {
    return <Page title={id} back={back}><Empty title={t("organizations.missing")} /></Page>
  }
  return (
    <Page title={item?.name ?? id} back={back}
      note={<><code>{id}</code>{item && !item.enabled && <Status tone="idle">{t("state.disabled")}</Status>}</>}
      tools={item && <>
        <Button onClick={() => setAction({ kind: "rename" })}>{t("organizations.rename")}</Button>
        {item.enabled
          ? <Button variant="danger" onClick={() => setAction({ kind: "disable" })}>{t("organizations.disable")}</Button>
          : <Button busy={enable.isPending} onClick={() => enable.mutate(true)}>{t("organizations.enable")}</Button>}
      </>}>
      <ErrorText error={enable.error ?? setRole.error} />
      <Section title={t("organizations.members")} tools={<Button onClick={() => setAction({ kind: "add" })}>{t("organizations.add")}</Button>}>
        <Loaded result={members} permission="manage_members">
          {(rows) => <Table label={t("organizations.members")} columns={columns} rows={rows} rowKey={(member) => member.user_id} />}
        </Loaded>
      </Section>
      {action?.kind === "rename" && item && <Rename item={item} path={path} onClose={close} />}
      {action?.kind === "add" && <AddMember save={(user, role) => setRole.mutateAsync({ user, role })} onClose={close} />}
      {action?.kind === "disable" && (
        <Confirm danger title={t("organizations.disableTitle", { name: item?.name })} action={t("organizations.disable")} onClose={close}
          run={() => enable.mutateAsync(false)}>
          <p>{t("organizations.disableBody")}</p>
        </Confirm>
      )}
      {action?.kind === "remove" && (
        <Confirm danger title={t("organizations.removeTitle", { user: action.user })} action={t("organizations.remove")} onClose={close}
          run={() => remove.mutateAsync(action.user)}>
          <p>{t("organizations.removeBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}

function Rename({ item, path, onClose }: { item: Organization; path: string; onClose: () => void }) {
  const { t } = useTranslation()
  const [name, setName] = useState(item.name)
  const rename = useAction(() => request<void>("PUT", `${path}/name`, { body: name.trim() }), ["organizations", "account"])
  const { busy, error, submit } = useSubmit(() => rename.mutateAsync(), onClose)
  return (
    <Dialog title={t("organizations.rename")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
    </>}>
      <TextField required label={t("organizations.name")} value={name} onChange={setName} />
      <ErrorText error={error} />
    </Dialog>
  )
}

function AddMember({ save, onClose }: { save: (user: string, role: Role) => Promise<void>; onClose: () => void }) {
  const { t } = useTranslation()
  const [user, setUser] = useState("")
  const [role, setRole] = useState<Role>("member")
  const { busy, error, submit } = useSubmit(() => save(user.trim(), role), onClose)
  return (
    <Dialog title={t("organizations.add")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("organizations.add")}</Button>
    </>}>
      <TextField code required label={t("filter.user_id")} hint={t("organizations.userHint")} value={user} onChange={setUser} />
      <SelectField label={t("organizations.role")} value={role} onChange={(value) => setRole(value as Role)}
        options={ROLES.map((value) => ({ value, label: t(`role.${value}`) }))} />
      <ErrorText error={error} />
    </Dialog>
  )
}
