import { Plus, UserMinus } from "lucide-react"
import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import { useAccess, useAccount, useAction, useMembers, useOrganizations, useOwnAccess, useUsers } from "@/api/queries"
import { ROLES, type Member, type Organization, type Role } from "@/api/types"
import { organization } from "@/lib/preferences"
import { navigate, to } from "@/lib/router"
import { useStore } from "@/lib/store"
import { Budgets } from "@/ui/account-access"
import { Actions, Button, Link, SelectField, TextField } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"
import { OwnCredentials } from "./own-credentials"

const Rules = lazy(() => import("@/policies").then(({ OrganizationRules }) => ({ default: OrganizationRules })))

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
    <Page title={t("nav.organizations")} tools={
      <Button variant="primary" onClick={() => setCreating(true)}><Plus size={16} aria-hidden />{t("organizations.create")}</Button>
    }>
      <Loaded result={result} permission="manage_organizations">
        {(data) => {
          const items = data.pages.flatMap((page) => page.items)
          return items.length
            ? <Table opens label={t("nav.organizations")} columns={columns} rows={items} rowKey={(item) => item.id} busy={result.isFetchingNextPage}
                more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
            : <Empty title={t("organizations.empty")}><p>{t("organizations.emptyBody")}</p></Empty>
        }}
      </Loaded>
      {creating && <CreateOrganization onClose={() => setCreating(false)} />}
    </Page>
  )
}

function CreateOrganization({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const me = useAccount().data?.account.user_id
  const users = useUsers().data ?? []
  const [name, setName] = useState("")
  const [id, setId] = useState("")
  const [owner, setOwner] = useState<string | null>(null)
  const create = useAction((body: { id: string; name: string; owner_id: string }) =>
    call("POST /organizations", { body }), ["organizations", "account"])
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
      <TextField code required label={t("organizations.owner")} hint={t("organizations.ownerHint")} suggestions={users.map((user) => user.id)} value={owner ?? me ?? ""} onChange={setOwner} />
      <ErrorText error={error} />
    </Dialog>
  )
}

export function OrganizationPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const access = useAccess({ organization_id: id })
  const organizations = useOrganizations()
  const [action, setAction] = useState<"rename" | "disable" | "delete" | null>(null)
  const item = organizations.data?.pages.flatMap((page) => page.items).find((entry) => entry.id === id)
  const enable = useAction((enabled: boolean) => call("PUT /organizations/{id}/enabled", { path: { id }, body: enabled }), ["organizations", "account"])
  const remove = useAction(() => call("DELETE /organizations/{id}", { path: { id } }), ["organizations", "account", "members"])
  const close = () => setAction(null)
  const back = { to: "/organizations", label: t("nav.organizations") }
  if (organizations.data && !organizations.hasNextPage && !item) {
    return <Page title={id} back={back}><Empty title={t("organizations.missing")} /></Page>
  }
  return (
    <Page title={item?.name ?? id} back={back}
      note={<><code>{id}</code>{item && !item.enabled && <Status tone="idle">{t("state.disabled")}</Status>}</>}
      tools={item && <>
        <Button onClick={() => setAction("rename")}>{t("organizations.rename")}</Button>
        {item.enabled
          ? <Button variant="danger" onClick={() => setAction("disable")}>{t("organizations.disable")}</Button>
          : <Button busy={enable.isPending} onClick={() => enable.mutate(true)}>{t("organizations.enable")}</Button>}
        <Button variant="danger" onClick={() => setAction("delete")}>{t("organizations.delete")}</Button>
      </>}>
      <ErrorText error={enable.error} />
      <Members id={id} />
      <Budgets result={access} />
      <Suspense fallback={<Loading rows={6} />}><Rules id={id} /></Suspense>
      {action === "rename" && item && <Rename item={item} onClose={close} />}
      {action === "disable" && (
        <Confirm danger title={t("organizations.disableTitle", { name: item?.name })} action={t("organizations.disable")} onClose={close}
          run={() => enable.mutateAsync(false)}>
          <p>{t("organizations.disableBody")}</p>
        </Confirm>
      )}
      {action === "delete" && (
        <Confirm danger title={t("organizations.deleteTitle", { name: item?.name })} action={t("organizations.delete")} onClose={close}
          run={async () => {
            await remove.mutateAsync()
            if (organization.get() === id) organization.set(null)
            toast(t("organizations.deleted", { name: item?.name }))
            navigate("/organizations")
          }}>
          <p>{t("organizations.deleteBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}

/** For administrators of an organization who do not manage the platform. */
export function OwnOrganizationPage() {
  const { t } = useTranslation()
  const account = useAccount()
  const chosen = useStore(organization)
  const administered = (account.data?.organizations ?? []).filter(({ role }) => role === "owner" || role === "admin").map((item) => item.organization)
  const current = administered.find(({ id }) => id === chosen) ?? administered[0]
  return (
    <Page title={t("organizations.own")}>
      <Loaded result={account}>
        {() => current ? <>
          {administered.length > 1 && <div className="filter-bar">
            <SelectField label={t("nav.organizations")} value={current.id} onChange={(id) => organization.set(id)}
              options={administered.map(({ id, name }) => ({ value: id, label: name || id }))} />
          </div>}
          <Members key={current.id} id={current.id} own />
          <OwnCredentials key={`credentials ${current.id}`} organization={current.id} />
          <OwnBudgets id={current.id} />
          <Suspense fallback={<Loading rows={6} />}><Rules id={current.id} own /></Suspense>
        </> : <Empty title={t("organizations.empty")} />}
      </Loaded>
    </Page>
  )
}

function OwnBudgets({ id }: { id: string }) {
  return <Budgets result={useOwnAccess(id)} />
}

type Action = { kind: "add" } | { kind: "remove"; user: string }

/** With `own` the requests are made as a member of the organization. */
function Members({ id, own }: { id: string; own?: boolean }) {
  const { t } = useTranslation()
  const as = own ? id : undefined
  const members = useMembers(id, as)
  const [action, setAction] = useState<Action | null>(null)
  const setRole = useAction(({ user, role }: { user: string; role: Role }) =>
    call("PUT /organizations/{id}/members/{user_id}", { path: { id, user_id: user }, organization: as, body: role }), ["members", "account"])
  const remove = useAction((user: string) =>
    call("DELETE /organizations/{id}/members/{user_id}", { path: { id, user_id: user }, organization: as }), ["members", "account"])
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
      cell: (member) => <Actions label={t("organizations.memberActions", { user: member.user_id })} items={[
        { icon: UserMinus, label: t("organizations.remove"), danger: true, onSelect: () => setAction({ kind: "remove", user: member.user_id }) },
      ]} />,
    },
  ]
  // Managing members is a right of its own, which the platform may withhold.
  if (own && members.error instanceof ApiError && members.error.kind === "forbidden") return null
  return (
    <Section title={t("organizations.members")} tools={<Button onClick={() => setAction({ kind: "add" })}>{t("organizations.add")}</Button>}>
      <ErrorText error={setRole.error} />
      <Loaded result={members} permission="manage_members">
        {(rows) => <Table label={t("organizations.members")} columns={columns} rows={rows} rowKey={(member) => member.user_id} />}
      </Loaded>
      {action?.kind === "add" && <AddMember save={(user, role) => setRole.mutateAsync({ user, role })} onClose={close} />}
      {action?.kind === "remove" && (
        <Confirm danger title={t("organizations.removeTitle", { user: action.user })} action={t("organizations.remove")} onClose={close}
          run={() => remove.mutateAsync(action.user)}>
          <p>{t("organizations.removeBody")}</p>
        </Confirm>
      )}
    </Section>
  )
}

function Rename({ item, onClose }: { item: Organization; onClose: () => void }) {
  const { t } = useTranslation()
  const [name, setName] = useState(item.name)
  const rename = useAction(() => call("PUT /organizations/{id}/name", { path: { id: item.id }, body: name.trim() }), ["organizations", "account"])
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
  const users = useUsers().data ?? []
  const [user, setUser] = useState("")
  const [role, setRole] = useState<Role>("member")
  const { busy, error, submit } = useSubmit(() => save(user.trim(), role), onClose)
  return (
    <Dialog title={t("organizations.add")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("organizations.add")}</Button>
    </>}>
      <TextField code required label={t("filter.user_id")} suggestions={users.map(({ id }) => id)} value={user} onChange={setUser} />
      <SelectField label={t("organizations.role")} value={role} onChange={(value) => setRole(value as Role)}
        options={ROLES.map((value) => ({ value, label: t(`role.${value}`) }))} />
      <ErrorText error={error} />
    </Dialog>
  )
}
