import { Plus } from "lucide-react"
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call, session } from "@/api/client"
import type { ConsoleUser } from "@/api/generated"
import { Button, Link, TextField } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

type DialogState = { kind: "add" } | { kind: "password" | "status"; user: ConsoleUser }

export function UsersPage() {
  const { t } = useTranslation()
  const users = useQuery({ queryKey: ["users"], queryFn: ({ signal }) => call("GET /operator/users", { signal }) })
  const client = useQueryClient()
  const [dialog, setDialog] = useState<DialogState | null>(null)
  const close = () => setDialog(null)
  const changed = () => void client.invalidateQueries({ queryKey: ["users"] })
  const columns: Column<ConsoleUser>[] = [
    { id: "username", label: t("users.username"), primary: true, sort: (u) => u.username, cell: (u) => u.username },
    { id: "role", label: t("users.role"), cell: (u) => t(u.administrator ? "users.admin" : "users.member") },
    {
      id: "state",
      label: t("users.account"),
      cell: (u) => (
        <Status tone={!u.enabled ? "idle" : u.has_password ? "clear" : "caution"}>
          {t(!u.enabled ? "users.disabled" : u.has_password ? "users.enabled" : "users.noPassword")}
        </Status>
      ),
    },
    {
      id: "usage",
      label: t("nav.usage"),
      cell: (u) => <Link to={`/usage?user_id=${encodeURIComponent(u.id)}`}>{t("nav.usage")}</Link>,
    },
    {
      id: "actions",
      label: t("table.actions"),
      cell: (u) => (
        <div className="actions">
          <Button variant="quiet" onClick={() => setDialog({ kind: "password", user: u })}>
            {t("users.reset")}
          </Button>
          {!u.administrator && (
            <Button variant="quiet" onClick={() => setDialog({ kind: "status", user: u })}>
              {t(u.enabled ? "users.disable" : "users.enable")}
            </Button>
          )}
        </div>
      ),
    },
  ]
  return (
    <Page
      title={t("nav.users")}
      tools={
        <Button variant="primary" onClick={() => setDialog({ kind: "add" })}>
          <Plus size={16} aria-hidden />
          {t("users.create")}
        </Button>
      }
    >
      <Loaded result={users} permission="manage_users">
        {(rows) => <Table label={t("nav.users")} columns={columns} rows={rows} rowKey={(u) => u.id} />}
      </Loaded>
      {dialog?.kind === "status" && (
        <Confirm
          title={dialog.user.username}
          action={t(dialog.user.enabled ? "users.disable" : "users.enable")}
          danger={dialog.user.enabled}
          onClose={close}
          run={async () => {
            await call("PUT /operator/users/{id}/enabled", {
              path: { id: dialog.user.id },
              body: { enabled: !dialog.user.enabled },
            })
            changed()
          }}
        >
          <p>{dialog.user.enabled ? t("users.disableConfirm", { name: dialog.user.username }) : t("users.enable")}</p>
        </Confirm>
      )}
      {dialog && dialog.kind !== "status" && (
        <PasswordDialog user={dialog.kind === "add" ? undefined : dialog.user} close={close} changed={changed} />
      )}
    </Page>
  )
}

function PasswordDialog({ user, close, changed }: { user?: ConsoleUser; close: () => void; changed: () => void }) {
  const { t } = useTranslation()
  const [username, setUsername] = useState(user?.username ?? "")
  const [password, setPassword] = useState("")
  const { busy, error, submit } = useSubmit(async () => {
    if (user) {
      await call("PUT /operator/users/{id}/password", { path: { id: user.id }, body: { password } })
      if (session.get()?.user_id === user.id) session.set(null)
    } else {
      await call("POST /operator/users", { body: { username: username.trim(), password } })
      toast(t("users.created"))
    }
    changed()
  }, close)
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
