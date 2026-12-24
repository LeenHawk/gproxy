import { Plus } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { query, request } from "@/api/client"
import { useAccount, useAction, useConfig, useKeys } from "@/api/queries"
import type { Key, KeySettings } from "@/api/types"
import { useFormat } from "@/lib/format"
import { organization } from "@/lib/preferences"
import { useStore } from "@/lib/store"
import { AccountSelect } from "@/ui/account-select"
import { Button, Field, Link, Menu, SelectField, TextField, Toggle } from "@/ui/controls"
import { Confirm, Dialog, SecretDialog, useSubmit } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

type Action = { kind: "create" } | { kind: "edit" | "rotate" | "revoke"; key: Key } | { kind: "secret"; secret: string; rotated: boolean }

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

  const path = (key: Key, suffix = "") =>
    `/keys/${encodeURIComponent(key.id)}${suffix}${key.user_id === me ? "" : query({ user_id: key.user_id })}`
  const revoke = useAction((key: Key) => request<void>("DELETE", path(key), { organization: selected }), ["keys"])
  const rotate = useAction((key: Key) => request<{ secret: string }>("POST", path(key, "/rotate"), { organization: selected }), ["keys"])

  const now = result.dataUpdatedAt
  const state = (key: Key) => {
    if (key.revoked) return <Status tone="idle">{t("keys.revoked")}</Status>
    if (key.expires_at_ms === null) return <span>{t("keys.unlimited")}</span>
    if (key.expires_at_ms <= now) return <Status tone="fault">{t("keys.expired")}</Status>
    return <time title={format.dateTime(key.expires_at_ms)}>{t("keys.expires", { time: format.relative(key.expires_at_ms) })}</time>
  }
  const columns: Column<Key>[] = [
    { id: "name", label: t("keys.name"), primary: true, cell: (key) => key.name || t("keys.unnamed"), sort: (key) => key.name },
    { id: "hint", label: t("keys.secret"), cell: (key) => <code>sk-gpmux-…{key.hint}</code> },
    ...(all ? [{ id: "user", label: t("filter.user_id"), cell: (key: Key) => key.user_id, sort: (key: Key) => key.user_id }] : []),
    { id: "policy", label: t("keys.policy"), cell: (key) => key.policy_id ?? t("keys.noPolicy"), sort: (key) => key.policy_id },
    { id: "expires", label: t("keys.validity"), cell: state, sort: (key) => key.expires_at_ms },
    { id: "created", label: t("keys.created"), numeric: true, cell: (key) => format.minute(key.created_at_ms), sort: (key) => key.created_at_ms },
    { id: "use", label: t("nav.usage"), cell: (key) => <Link to={`/usage?key_id=${encodeURIComponent(key.id)}`}>{t("keys.showUsage")}</Link> },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (key) => !key.revoked && <Menu label={t("keys.actions", { name: key.name })} items={[
        { label: t("keys.edit"), onSelect: () => setAction({ kind: "edit", key }) },
        ...(key.user_id === me ? [{ label: t("keys.rotate"), onSelect: () => setAction({ kind: "rotate", key }) }] : []),
        { label: t("keys.revoke"), danger: true, onSelect: () => setAction({ kind: "revoke", key }) },
      ]} />,
    },
  ]

  return (
    <Page title={t("nav.keys")} note={t("keys.note")} tools={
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
      {action?.kind === "create" && <KeyForm account={selected} onClose={close}
        onIssued={(secret) => setAction({ kind: "secret", secret, rotated: false })} />}
      {action?.kind === "edit" && <KeyForm account={selected} current={action.key} path={path(action.key)} onClose={close} />}
      {action?.kind === "rotate" && (
        <Confirm title={t("keys.rotateTitle", { name: action.key.name })} action={t("keys.rotate")} onClose={() =>
          setAction((current) => (current?.kind === "secret" ? current : null))}
          run={async () => {
            const { secret } = await rotate.mutateAsync(action.key)
            setAction({ kind: "secret", secret, rotated: true })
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
        <SecretDialog title={t(action.rotated ? "keys.rotated" : "keys.issued")} note={t("keys.secretNote")} secret={action.secret} onClose={close} />
      )}
    </Page>
  )
}

/** Local date and time as the input element writes it. */
const toLocal = (ms: number) => new Date(ms - new Date(ms).getTimezoneOffset() * 60_000).toISOString().slice(0, 16)

function KeyForm({ account, current, path, onIssued, onClose }: {
  account: string | null
  current?: Key
  path?: string
  onIssued?: (secret: string) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const config = useConfig()
  const [name, setName] = useState(current?.name ?? "")
  const [policy, setPolicy] = useState(current?.policy_id ?? "")
  const [expires, setExpires] = useState(current?.expires_at_ms ? toLocal(current.expires_at_ms) : "")
  const policies = [...new Set([...Object.keys(config.data?.value.accounting.rules.ceilings ?? {}), ...(current?.policy_id ? [current.policy_id] : [])])]
  const save = useAction(async () => {
    const unchanged = current?.expires_at_ms && toLocal(current.expires_at_ms) === expires
    const body: KeySettings = {
      name: name.trim(), policy_id: policy || null,
      // The input has no seconds. Keep the exact time unless it was edited.
      expires_at_ms: unchanged ? current.expires_at_ms : expires ? new Date(expires).getTime() : null,
    }
    if (path) {
      await request<void>("PUT", path, { body, organization: account })
      return null
    }
    return request<{ secret: string }>("POST", "/keys", { body, organization: account })
  }, ["keys"])
  const { busy, error, submit } = useSubmit(async () => {
    const issued = await save.mutateAsync()
    if (issued) onIssued?.(issued.secret)
    else {
      toast(t("keys.saved", { name }))
      onClose()
    }
  }, () => {})
  return (
    <Dialog title={current ? t("keys.edit") : t("keys.create")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{current ? t("action.save") : t("keys.create")}</Button>
    </>}>
      <TextField required label={t("keys.name")} hint={t("keys.nameHint")} value={name} onChange={setName} />
      <SelectField label={t("keys.policy")} hint={t("keys.policyHint")} value={policy} onChange={setPolicy}
        options={[{ value: "", label: t("keys.noPolicy") }, ...policies.map((id) => ({ value: id, label: id }))]} />
      <Field label={t("keys.expiry")} hint={t("keys.expiryHint")}>
        {(field) => <input {...field} type="datetime-local" value={expires} onChange={(event) => setExpires(event.target.value)} />}
      </Field>
      <ErrorText error={error} />
    </Dialog>
  )
}
