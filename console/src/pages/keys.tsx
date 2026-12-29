import { Ban, Eye, Pencil, Plus, RefreshCw } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAccount, useAction, useConfig, useKeys } from "@/api/queries"
import type { Key, KeyPrefix, ReplaceKey } from "@/api/types"
import { useFormat } from "@/lib/format"
import { organization } from "@/lib/preferences"
import { useStore } from "@/lib/store"
import { AccountSelect } from "@/ui/account-select"
import { Actions, Button, Field, Link, SelectField, TextField, Toggle } from "@/ui/controls"
import { Confirm, Dialog, SecretDialog, useSubmit } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

type Action = { kind: "create" } | { kind: "edit" | "rotate" | "revoke"; key: Key } | { kind: "secret"; secret: string; title: string }

export function KeyState({ item: { revoked, expires_at_ms }, now }: { item: Key; now: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  if (revoked) return <Status tone="idle">{t("keys.revoked")}</Status>
  if (expires_at_ms === null) return <span>{t("keys.unlimited")}</span>
  if (expires_at_ms <= now) return <Status tone="fault">{t("keys.expired")}</Status>
  return <time title={format.dateTime(expires_at_ms)}>{t("keys.expires", { time: format.relative(expires_at_ms) })}</time>
}

export function KeysPage() {
  const { t } = useTranslation()
  const format = useFormat()
  const account = useAccount()
  const selected = useStore(organization)
  const role = account.data?.organizations.find((item) => item.organization.id === selected)?.role
  const administers = role === "owner" || role === "admin"
  const [everyone, setEveryone] = useState(false)
  const [revoked, setRevoked] = useState(false)
  const all = everyone && administers
  const result = useKeys(selected, all)
  const [action, setAction] = useState<Action | null>(null)
  const me = account.data?.account.user_id
  const close = () => setAction(null)

  const revoke = useAction((key: Key) => call("DELETE /keys/{id}", {
    organization: selected, path: { id: key.id }, query: { user_id: key.user_id === me ? undefined : key.user_id },
  }), ["keys"])
  const rotate = useAction((key: Key) =>
    call("POST /keys/{id}/rotate", { organization: selected, path: { id: key.id } }), ["keys"])

  const reveal = useAction((key: Key) =>
    call("POST /keys/{id}/secret", { organization: selected, path: { id: key.id } }), [])

  const now = result.dataUpdatedAt
  const columns: Column<Key>[] = [
    { id: "name", label: t("keys.name"), primary: true, cell: (key) => key.name || t("keys.unnamed"), sort: (key) => key.name },
    { id: "hint", label: t("keys.secret"), cell: (key) => <code>{key.hint}</code> },
    ...(all ? [{ id: "user", label: t("filter.user_id"), cell: (key: Key) => key.user_id, sort: (key: Key) => key.user_id }] : []),
    { id: "policy", label: t("keys.policy"), cell: (key) => key.policy_id ?? t("keys.noPolicy"), sort: (key) => key.policy_id },
    { id: "expires", label: t("keys.validity"), cell: (key) => <KeyState item={key} now={now} />, sort: (key) => key.expires_at_ms },
    { id: "created", label: t("keys.created"), numeric: true, cell: (key) => format.minute(key.created_at_ms), sort: (key) => key.created_at_ms },
    { id: "use", label: t("nav.usage"), cell: (key) => <Link to={`/usage?key_id=${encodeURIComponent(key.id)}`}>{t("keys.showUsage")}</Link> },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (key) => !key.revoked && <Actions label={t("keys.actions", { name: key.name })} items={[
        ...(key.user_id === me && key.kept ? [{ icon: Eye, label: t("keys.reveal"), onSelect: () => reveal.mutate(key, {
          onSuccess: ({ secret }) => setAction({ kind: "secret", secret, title: key.name || t("keys.unnamed") }),
          onError: (error) => toast(error.message, "fault"),
        }) }] : []),
        { icon: Pencil, label: t("keys.edit"), onSelect: () => setAction({ kind: "edit", key }) },
        ...(key.user_id === me ? [{ icon: RefreshCw, label: t("keys.rotate"), onSelect: () => setAction({ kind: "rotate", key }) }] : []),
        { icon: Ban, label: t("keys.revoke"), danger: true, onSelect: () => setAction({ kind: "revoke", key }) },
      ]} />,
    },
  ]

  return (
    <Page title={t("nav.keys")} tools={
      <Button variant="primary" onClick={() => setAction({ kind: "create" })}><Plus size={16} aria-hidden />{t("keys.create")}</Button>
    }>
      <div className="filter-bar">
        <AccountSelect />
        {administers && <Toggle label={t("keys.everyone")} checked={everyone} onChange={setEveryone} />}
        <Toggle label={t("keys.showRevoked")} checked={revoked} onChange={setRevoked} />
      </div>
      <Loaded result={result} permission="manage_keys" rows={6}>
        {(data) => {
          const keys = data.pages.flatMap((page) => page.items).filter((key) => revoked || !key.revoked)
          return keys.length || result.hasNextPage
            ? <Table label={t("nav.keys")} columns={columns} rows={keys} rowKey={(key) => key.id} busy={result.isFetchingNextPage}
                more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
            : <Empty title={t("keys.empty")}><p>{t("keys.emptyBody")}</p></Empty>
        }}
      </Loaded>
      {action?.kind === "create" && <KeyForm onClose={close} save={async (body, prefix) => {
        const { secret } = await call("POST /keys", { body: { ...body, prefix }, organization: selected })
        setAction({ kind: "secret", secret, title: t("keys.issued") })
      }} />}
      {action?.kind === "edit" && <KeyForm current={action.key} onClose={close} save={async (body) => {
        const { id, user_id } = action.key
        await call("PUT /keys/{id}", { body, organization: selected, path: { id }, query: { user_id: user_id === me ? undefined : user_id } })
        close()
      }} />}
      {action?.kind === "rotate" && (
        <Confirm title={t("keys.rotateTitle", { name: action.key.name })} action={t("keys.rotate")} onClose={() =>
          setAction((current) => (current?.kind === "secret" ? current : null))}
          run={async () => {
            const { secret } = await rotate.mutateAsync(action.key)
            setAction({ kind: "secret", secret, title: t("keys.rotated") })
          }}>
          <p>{t("keys.rotateBody")}</p>
        </Confirm>
      )}
      {action?.kind === "revoke" && (
        <Confirm danger title={t("keys.revokeTitle", { name: action.key.name })} action={t("keys.revoke")} onClose={close}
          run={async () => {
            await revoke.mutateAsync(action.key)
            toast(t("keys.revokedDone", { name: action.key.name }))
          }}>
          <p>{t("keys.revokeBody")}</p>
        </Confirm>
      )}
      {action?.kind === "secret" && (
        <SecretDialog title={action.title} secret={action.secret} onClose={close} />
      )}
    </Page>
  )
}

/** Local date and time as the input element writes it. */
const toLocal = (ms: number) => new Date(ms - new Date(ms).getTimezoneOffset() * 60_000).toISOString().slice(0, 16)

export function KeyForm({ current, save, onClose, children }: {
  current?: Key
  /** Also closes the form. */
  save: (body: ReplaceKey, prefix: KeyPrefix) => Promise<void>
  onClose: () => void
  children?: ReactNode
}) {
  const { t } = useTranslation()
  const config = useConfig()
  const [name, setName] = useState(current?.name ?? "")
  const [prefix, setPrefix] = useState<KeyPrefix>("sk-")
  const [policy, setPolicy] = useState(current?.policy_id ?? "")
  const [expires, setExpires] = useState(current?.expires_at_ms ? toLocal(current.expires_at_ms) : "")
  const policies = [...new Set([...Object.keys(config.data?.value.accounting.rules.ceilings ?? {}), ...(current?.policy_id ? [current.policy_id] : [])])]
  const store = useAction(async () => {
    const unchanged = current?.expires_at_ms && toLocal(current.expires_at_ms) === expires
    const body: ReplaceKey = {
      name: name.trim(), policy_id: policy || null,
      // The input has no seconds. Keep the exact time unless it was edited.
      expires_at_ms: unchanged ? current.expires_at_ms : expires ? new Date(expires).getTime() : null,
    }
    await save(body, prefix)
    if (current) toast(t("keys.saved", { name }))
  }, ["keys"])
  const { busy, error, submit } = useSubmit(() => store.mutateAsync(), () => {})
  return (
    <Dialog title={current ? t("keys.edit") : t("keys.create")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{current ? t("action.save") : t("keys.create")}</Button>
    </>}>
      {children}
      <TextField required label={t("keys.name")} value={name} onChange={setName} />
      {!current && <SelectField label={t("keys.prefix")} value={prefix} onChange={(value) => setPrefix(value as KeyPrefix)}
        options={[{ value: "sk-", label: t("keys.prefixSk") }, { value: "at-", label: t("keys.prefixAt") }]} />}
      <SelectField label={t("keys.policy")} value={policy} onChange={setPolicy}
        options={[{ value: "", label: t("keys.noPolicy") }, ...policies.map((id) => ({ value: id, label: id }))]} />
      <Field label={t("keys.expiry")} hint={t("keys.expiryHint")}>
        {(field) => <input {...field} type="datetime-local" value={expires} onChange={(event) => setExpires(event.target.value)} />}
      </Field>
      <ErrorText error={error} />
    </Dialog>
  )
}
