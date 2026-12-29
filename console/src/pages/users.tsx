import { Ban, Eye, Pencil, Plus, UserMinus } from "lucide-react"
import { useInfiniteQuery, useQuery } from "@tanstack/react-query"
import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { call, session } from "@/api/client"
import { useAccess, useAction, useOrganizations, useUsers } from "@/api/queries"
import { ROLES, type ConsoleUser, type Key, type Membership, type Role } from "@/api/types"
import { useFormat } from "@/lib/format"
import { navigate, to } from "@/lib/router"
import { Budgets, CallableModels } from "@/ui/account-access"
import { Actions, Button, Link, SelectField, TextField } from "@/ui/controls"
import { Confirm, Dialog, SecretDialog, useSubmit } from "@/ui/dialog"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"
import { KeyForm, KeyState } from "./keys"

const Rules = lazy(() => import("@/policies").then(({ AccountRules }) => ({ default: AccountRules })))
const Groups = lazy(() => import("@/policies").then(({ UserGroups }) => ({ default: UserGroups })))

function UserState({ user }: { user: ConsoleUser }) {
  const { t } = useTranslation()
  return (
    <Status tone={!user.enabled ? "idle" : user.has_password ? "clear" : "caution"}>
      {t(!user.enabled ? "users.disabled" : user.has_password ? "users.enabled" : "users.noPassword")}
    </Status>
  )
}

export function UsersPage() {
  const { t } = useTranslation()
  const users = useUsers()
  const [adding, setAdding] = useState(false)
  const columns: Column<ConsoleUser>[] = [
    { id: "username", label: t("users.username"), primary: true, sort: (u) => u.username, cell: (u) => <Link to={to("users", u.id)}>{u.username}</Link> },
    { id: "role", label: t("users.role"), sort: (u) => Number(u.administrator), cell: (u) => t(u.administrator ? "users.admin" : "users.member") },
    { id: "state", label: t("users.account"), cell: (u) => <UserState user={u} /> },
    { id: "usage", label: t("nav.usage"), cell: (u) => <Link to={`/usage?user_id=${encodeURIComponent(u.id)}`}>{t("nav.usage")}</Link> },
  ]
  return (
    <Page title={t("nav.users")} tools={
      <Button variant="primary" onClick={() => setAdding(true)}><Plus size={16} aria-hidden />{t("users.create")}</Button>
    }>
      <Loaded result={users} permission="manage_users">
        {(rows) => <Table opens label={t("nav.users")} columns={columns} rows={rows} rowKey={(u) => u.id} />}
      </Loaded>
      <Suspense fallback={<Loading rows={3} />}><Groups /></Suspense>
      {adding && <PasswordDialog close={() => setAdding(false)} />}
    </Page>
  )
}

export function UserPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const users = useUsers()
  const access = useAccess({ user_id: id })
  const [dialog, setDialog] = useState<"password" | "sessions" | "disable" | "delete" | null>(null)
  const user = users.data?.find((item) => item.id === id)
  const name = user?.username ?? id
  const close = () => setDialog(null)
  const enable = useAction((enabled: boolean) => call("PUT /operator/users/{id}/enabled", { path: { id }, body: { enabled } }), ["users"])
  const remove = useAction(() => call("DELETE /operator/users/{id}", { path: { id } }), ["users", "members"])
  const back = { to: "/users", label: t("nav.users") }
  if (users.data && !user) return <Page title={id} back={back}><Empty title={t("users.missing")} /></Page>
  return (
    <Page title={name} back={back}
      note={user && <span className="flex flex-wrap items-center gap-x-4">
        {name !== id && <code>{id}</code>}
        <span>{t(user.administrator ? "users.admin" : "users.member")}</span>
        <UserState user={user} />
        <Link to={`/usage?user_id=${encodeURIComponent(id)}`}>{t("nav.usage")}</Link>
      </span>}
      tools={user && <>
        <Button onClick={() => setDialog("password")}>{t("users.reset")}</Button>
        <Button onClick={() => setDialog("sessions")}>{t("users.endSessions")}</Button>
        {!user.initial && (user.enabled
          ? <Button variant="danger" onClick={() => setDialog("disable")}>{t("users.disable")}</Button>
          : <Button busy={enable.isPending} onClick={() => enable.mutate(true)}>{t("users.enable")}</Button>)}
        {!user.initial && user.id !== session.get()?.user_id &&
          <Button variant="danger" onClick={() => setDialog("delete")}>{t("users.delete")}</Button>}
      </>}>
      <ErrorText error={enable.error} />
      <Budgets result={access} />
      <Suspense fallback={<Loading rows={6} />}><Rules id={id} /></Suspense>
      <CallableModels result={access} />
      <Organizations id={id} />
      <Keys id={id} />
      {dialog === "password" && <PasswordDialog user={user} close={close} />}
      {dialog === "sessions" && (
        <Confirm title={t("users.endSessionsTitle", { name })} action={t("users.endSessions")} onClose={close}
          run={async () => {
            await call("DELETE /operator/users/{id}/sessions", { path: { id } })
            if (session.get()?.user_id === id) session.set(null)
            else toast(t("users.sessionsEnded"))
          }}>
          <p>{t("users.endSessionsBody")}</p>
        </Confirm>
      )}
      {dialog === "disable" && (
        <Confirm danger title={name} action={t("users.disable")} onClose={close} run={() => enable.mutateAsync(false)}>
          <p>{t("users.disableConfirm", { name })}</p>
        </Confirm>
      )}
      {dialog === "delete" && (
        <Confirm danger title={t("users.deleteTitle", { name })} action={t("users.delete")} onClose={close}
          run={async () => {
            await remove.mutateAsync()
            toast(t("users.deleted", { name }))
            navigate("/users")
          }}>
          <p>{t("users.deleteBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}

function Organizations({ id }: { id: string }) {
  const { t } = useTranslation()
  const result = useQuery({ queryKey: ["members", "of", id], queryFn: ({ signal }) => call("GET /operator/users/{id}/organizations", { path: { id }, signal }) })
  const [dialog, setDialog] = useState<"add" | Membership | null>(null)
  const set = useAction(({ organization, role }: { organization: string; role: Role }) =>
    call("PUT /organizations/{id}/members/{user_id}", { path: { id: organization, user_id: id }, body: role }), ["members", "account"])
  const remove = useAction((organization: string) =>
    call("DELETE /organizations/{id}/members/{user_id}", { path: { id: organization, user_id: id } }), ["members", "account"])
  const close = () => setDialog(null)
  const columns: Column<Membership>[] = [
    { id: "name", label: t("organizations.name"), primary: true, cell: ({ organization }) => <Link to={to("organizations", organization.id)}>{organization.name || organization.id}</Link> },
    {
      id: "role", label: t("organizations.role"),
      cell: ({ organization, role }) => (
        <select aria-label={t("organizations.roleOf", { user: organization.name })} value={role} disabled={set.isPending}
          onChange={(event) => set.mutate({ organization: organization.id, role: event.target.value as Role })}>
          {ROLES.map((value) => <option key={value} value={value}>{t(`role.${value}`)}</option>)}
        </select>
      ),
    },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (item) => <Actions label={t("organizations.memberActions", { user: item.organization.name })} items={[
        { icon: UserMinus, label: t("organizations.remove"), danger: true, onSelect: () => setDialog(item) },
      ]} />,
    },
  ]
  return (
    <Section title={t("nav.organizations")} tools={<Button onClick={() => setDialog("add")}><Plus size={16} aria-hidden />{t("users.join")}</Button>}>
      <ErrorText error={set.error} />
      <Loaded result={result} rows={2} permission="manage_users">
        {(rows) => rows.length
          ? <Table label={t("nav.organizations")} columns={columns} rows={rows} rowKey={({ organization }) => organization.id} />
          : <p className="hint">{t("users.noOrganization")}</p>}
      </Loaded>
      {dialog === "add" && <Join taken={result.data?.map(({ organization }) => organization.id) ?? []} onClose={close}
        save={(organization, role) => set.mutateAsync({ organization, role })} />}
      {dialog && dialog !== "add" && (
        <Confirm danger title={t("organizations.removeTitle", { user: id })} action={t("organizations.remove")} onClose={close}
          run={() => remove.mutateAsync(dialog.organization.id)}>
          <p>{t("organizations.removeBody")}</p>
        </Confirm>
      )}
    </Section>
  )
}

function Join({ taken, save, onClose }: { taken: string[]; save: (organization: string, role: Role) => Promise<void>; onClose: () => void }) {
  const { t } = useTranslation()
  const organizations = useOrganizations().data?.pages.flatMap((page) => page.items) ?? []
  const [organization, setOrganization] = useState("")
  const [role, setRole] = useState<Role>("member")
  const { busy, error, submit } = useSubmit(() => save(organization.trim(), role), onClose)
  return (
    <Dialog title={t("users.join")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
    </>}>
      <TextField code required label={t("nav.organizations")} value={organization} onChange={setOrganization}
        suggestions={organizations.map((item) => item.id).filter((item) => !taken.includes(item))} />
      <SelectField label={t("organizations.role")} value={role} onChange={(value) => setRole(value as Role)}
        options={ROLES.map((value) => ({ value, label: t(`role.${value}`) }))} />
      <ErrorText error={error} />
    </Dialog>
  )
}

type KeyAction = { kind: "create" } | { kind: "edit" | "revoke"; key: Key } | { kind: "secret"; secret: string; title: string }

function Keys({ id }: { id: string }) {
  const { t } = useTranslation()
  const format = useFormat()
  const [action, setAction] = useState<KeyAction | null>(null)
  const [account, setAccount] = useState("")
  const memberships = useQuery({ queryKey: ["members", "of", id], queryFn: ({ signal }) => call("GET /operator/users/{id}/organizations", { path: { id }, signal }) })
  const result = useInfiniteQuery({
    queryKey: ["keys", "of", id],
    queryFn: ({ pageParam, signal }) => call("GET /operator/users/{id}/keys", { path: { id }, query: { cursor: pageParam }, signal }),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_cursor,
  })
  const revoke = useAction((key: Key) => call("DELETE /operator/users/{id}/keys/{key}", { path: { id, key: key.id } }), ["keys"])
  const reveal = useAction((key: Key) => call("POST /operator/users/{id}/keys/{key}/secret", { path: { id, key: key.id } }), [])
  const close = () => setAction(null)
  const columns: Column<Key>[] = [
    { id: "name", label: t("keys.name"), primary: true, cell: (key) => key.name || t("keys.unnamed"), sort: (key) => key.name },
    { id: "hint", label: t("keys.secret"), cell: (key) => <code>{key.hint}</code> },
    { id: "account", label: t("account.actAs"), cell: (key) => key.organization_id ?? "–", sort: (key) => key.organization_id },
    { id: "policy", label: t("keys.policy"), cell: (key) => key.policy_id ?? t("keys.noPolicy"), sort: (key) => key.policy_id },
    { id: "expires", label: t("keys.validity"), cell: (key) => <KeyState item={key} now={result.dataUpdatedAt} />, sort: (key) => key.expires_at_ms },
    { id: "created", label: t("keys.created"), numeric: true, cell: (key) => format.minute(key.created_at_ms), sort: (key) => key.created_at_ms },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (key) => !key.revoked && <Actions label={t("keys.actions", { name: key.name })} items={[
        ...(key.kept ? [{ icon: Eye, label: t("keys.reveal"), onSelect: () => reveal.mutate(key, {
          onSuccess: ({ secret }) => setAction({ kind: "secret", secret, title: key.name || t("keys.unnamed") }),
          onError: (error) => toast(error.message, "fault"),
        }) }] : []),
        { icon: Pencil, label: t("keys.edit"), onSelect: () => setAction({ kind: "edit", key }) },
        { icon: Ban, label: t("keys.revoke"), danger: true, onSelect: () => setAction({ kind: "revoke", key }) },
      ]} />,
    },
  ]
  return (
    <Section title={t("nav.keys")} tools={<Button onClick={() => {
      setAccount("")
      setAction({ kind: "create" })
    }}><Plus size={16} aria-hidden />{t("keys.create")}</Button>}>
      <Loaded result={result} rows={3} permission="manage_keys">
        {(data) => {
          const keys = data.pages.flatMap((page) => page.items)
          return keys.length
            ? <Table label={t("nav.keys")} columns={columns} rows={keys} rowKey={(key) => key.id} busy={result.isFetchingNextPage}
                more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
            : <p className="hint">{t("keys.empty")}</p>
        }}
      </Loaded>
      {action?.kind === "create" && (
        <KeyForm onClose={close} save={async (body, prefix) => {
          const { secret } = await call("POST /operator/users/{id}/keys", { path: { id }, body: { ...body, prefix, organization_id: account || null } })
          setAction({ kind: "secret", secret, title: t("keys.issued") })
        }}>
          {!!memberships.data?.length && <SelectField label={t("account.actAs")} value={account} onChange={setAccount}
            options={[{ value: "", label: t("account.personal", { user: id }) }, ...memberships.data.map(({ organization }) => ({ value: organization.id, label: organization.name || organization.id }))]} />}
        </KeyForm>
      )}
      {action?.kind === "edit" && <KeyForm current={action.key} onClose={close} save={async (body) => {
        await call("PUT /operator/users/{id}/keys/{key}", { path: { id, key: action.key.id }, body })
        close()
      }} />}
      {action?.kind === "revoke" && (
        <Confirm danger title={t("keys.revokeTitle", { name: action.key.name })} action={t("keys.revoke")} onClose={close} run={() => revoke.mutateAsync(action.key)}>
          <p>{t("keys.revokeBody")}</p>
        </Confirm>
      )}
      {action?.kind === "secret" && <SecretDialog title={action.title} secret={action.secret} onClose={close} />}
    </Section>
  )
}

function PasswordDialog({ user, close }: { user?: ConsoleUser; close: () => void }) {
  const { t } = useTranslation()
  const [username, setUsername] = useState(user?.username ?? "")
  const [password, setPassword] = useState("")
  const save = useAction(async () => {
    if (user) {
      await call("PUT /operator/users/{id}/password", { path: { id: user.id }, body: { password } })
      if (session.get()?.user_id === user.id) session.set(null)
    } else {
      await call("POST /operator/users", { body: { username: username.trim(), password } })
      toast(t("users.created"))
    }
  }, ["users"])
  const { busy, error, submit } = useSubmit(() => save.mutateAsync(), close)
  return (
    <Dialog
      title={user ? `${t("users.reset")} · ${user.username}` : t("users.create")}
      onClose={close}
      onSubmit={submit}
      footer={
        <>
          <Button onClick={close}>{t("action.cancel")}</Button>
          <Button type="submit" variant="primary" busy={busy}>
            {t("action.save")}
          </Button>
        </>
      }
    >
      {!user && (
        <TextField autoComplete="off" required label={t("users.username")} value={username} onChange={setUsername} />
      )}
      <TextField
        type="password"
        required
        minLength={8}
        maxLength={1024}
        autoComplete="new-password"
        placeholder={t("users.minLength")}
        label={t("users.password")}
        value={password}
        onChange={setPassword}
      />
      {user && <p>{t("users.resetHint")}</p>}
      <ErrorText error={error} />
    </Dialog>
  )
}
