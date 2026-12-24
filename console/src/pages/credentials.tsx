import { Plus } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { request } from "@/api/client"
import { useAction, useChannels, useConfig, useCredentials, useUpstreams } from "@/api/queries"
import type { CredentialVersion, CredentialView, Upstream } from "@/api/types"
import { editProvider, useDraft } from "@/lib/draft"
import { navigate, to } from "@/lib/router"
import { health, problems } from "@/lib/upstream"
import { Button, Field, Link, SelectField, TextField } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { ProblemText } from "@/ui/problem"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { SignInDialog } from "./credential-sign-in"

export function CredentialsPage() {
  const { t } = useTranslation()
  const credentials = useCredentials()
  const upstreams = useUpstreams()
  const [dialog, setDialog] = useState<"add" | "sign-in" | null>(null)
  const states = new Map(upstreams.data?.map((item) => [item.credential_id, item]))
  const columns: Column<CredentialView>[] = [
    {
      id: "id", label: t("filter.credential_id"), primary: true, sort: (item) => item.id,
      cell: (item) => <Link to={to("credentials", item.id)}>{item.id}</Link>,
    },
    { id: "state", label: t("credentials.state"), cell: (item) => <CredentialState item={item} upstream={states.get(item.id)} now={upstreams.dataUpdatedAt} /> },
    { id: "providers", label: t("nav.providers"), cell: (item) => item.providers.join(", ") || <span className="faint">{t("credentials.unbound")}</span> },
    { id: "version", label: t("credentials.version"), numeric: true, cell: (item) => item.version ?? "–", sort: (item) => item.version },
  ]
  return (
    <Page title={t("nav.credentials")} note={t("credentials.note")} tools={<>
      <Button onClick={() => setDialog("sign-in")}>{t("login.open")}</Button>
      <Button variant="primary" onClick={() => setDialog("add")}><Plus size={16} aria-hidden />{t("credentials.add")}</Button>
    </>}>
      <Loaded result={credentials} permission="manage_credentials" rows={6}>
        {(items) => items.length
          ? <Table label={t("nav.credentials")} columns={columns} rows={items} rowKey={(item) => item.id} />
          : <Empty title={t("credentials.empty")}><p>{t("credentials.emptyBody")}</p></Empty>}
      </Loaded>
      {dialog === "add" && <AddCredential onClose={() => setDialog(null)} />}
      {dialog === "sign-in" && <SignInDialog onClose={() => setDialog(null)} />}
    </Page>
  )
}

export function CredentialState({ item, upstream, now }: { item: CredentialView; upstream?: Upstream; now: number }) {
  const { t } = useTranslation()
  if (item.version === null) return <Status tone="fault">{t("credentials.notStored")}</Status>
  if (!item.enabled) return <Status tone="idle">{t("state.disabled")}</Status>
  const found = upstream ? problems(upstream, now) : []
  if (!upstream || !found.length) return <span>{t("state.enabled")}</span>
  return (
    <Status tone={health(upstream, now)}>
      <ProblemText problem={found[0]!} />{found.length > 1 && ` ${t("providers.others", { count: found.length - 1 })}`}
    </Status>
  )
}

/** What a stored secret is: text for a generic profile, or a vendor's own form. */
export function SecretFields({ channel, setChannel, secret, setSecret }: {
  channel: string
  setChannel: (value: string) => void
  secret: string
  setSecret: (value: string) => void
}) {
  const { t } = useTranslation()
  const channels = useChannels()
  const kinds = channels.data?.find((item) => item.id === channel)?.credentialKinds.join(", ")
  return (
    <>
      <SelectField label={t("secret.format")} value={channel} onChange={setChannel}
        hint={channel ? t("secret.vendorHint", { kinds: kinds || "–" }) : t("secret.plainHint")}
        options={[
          { value: "", label: t("secret.plain") },
          ...(channels.data ?? []).map((item) => ({ value: item.id, label: item.displayName })),
        ]} />
      <Field label={t("secret.label")} hint={t("secret.hint")}>
        {(field) => (
          <textarea {...field} className="code" rows={4} required autoComplete="off" autoCapitalize="none" spellCheck={false}
            value={secret} onChange={(event) => setSecret(event.target.value)} />
        )}
      </Field>
    </>
  )
}

function AddCredential({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const { document, edit } = useDraft()
  const config = useConfig()
  const [id, setId] = useState("")
  const [channel, setChannel] = useState("")
  const [secret, setSecret] = useState("")
  const [provider, setProvider] = useState("")
  const create = useAction((body: { id: string; secret: string; channel: string | null }) =>
    request<CredentialVersion>("POST", "/operator/credentials", { body }), ["credentials", "upstreams"])
  const { busy, error, submit } = useSubmit(
    () => create.mutateAsync({ id: id.trim(), secret: secret.trim(), channel: channel || null }),
    () => {
      if (provider) {
        editProvider(edit, provider, (current) => ({
          ...current, credentials: [...current.credentials, { id: id.trim(), weight: null, slots: null }],
        }))
      }
      onClose()
      navigate(to("credentials", id.trim()))
    },
  )
  return (
    <Dialog title={t("credentials.add")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("credentials.store")}</Button>
    </>}>
      <TextField code required label={t("credentials.id")} hint={t("credentials.idHint")} value={id} onChange={setId} />
      <SecretFields channel={channel} setChannel={setChannel} secret={secret} setSecret={setSecret} />
      {config.data && (
        <SelectField label={t("credentials.bind")} hint={t("credentials.bindHint")} value={provider} onChange={setProvider}
          options={[{ value: "", label: t("credentials.bindNone") }, ...(document?.providers ?? []).map((item) => ({ value: item.id, label: item.name }))]} />
      )}
      <ErrorText error={error} />
    </Dialog>
  )
}
