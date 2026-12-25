import { Plus } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useCredentials, useUpstreams } from "@/api/queries"
import type { CredentialView, Provider, Upstream } from "@/api/types"
import { useDraft } from "@/lib/draft"
import { to } from "@/lib/router"
import { health, problems } from "@/lib/upstream"
import { Button, Link, SelectField } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { ProblemText } from "@/ui/problem"
import { Empty, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { CredentialDialog } from "./credential-dialog"
import { ProviderNavigation } from "@/ui/provider-parts"
import { setupPath } from "./setup"

export function CredentialsPage() {
  const { t } = useTranslation()
  const credentials = useCredentials()
  const upstreams = useUpstreams()
  const { document, readOnly } = useDraft()
  const [adding, setAdding] = useState(false)
  const states = new Map(upstreams.data?.map((item) => [item.credential_id, item]))
  const columns: Column<CredentialView>[] = [
    {
      id: "id", label: t("filter.credential_id"), primary: true, sort: (item) => item.id,
      cell: (item) => <Link to={to("credentials", item.id)}>{item.id}</Link>,
    },
    { id: "state", label: t("credentials.state"), cell: (item) => <CredentialState item={item} upstream={states.get(item.id)} now={upstreams.dataUpdatedAt} /> },
    { id: "providers", label: t("nav.providers"), cell: (item) => item.providers.length ? <span className="flex flex-wrap gap-2">
      {item.providers.map(id => <Link key={id} to={to("providers", id)}>{id}</Link>)}
    </span> : <span className="faint">{t("credentials.unbound")}</span> },
    { id: "version", label: t("credentials.version"), numeric: true, cell: (item) => item.version ?? "–", sort: (item) => item.version },
  ]
  return (
    <Page title={t("nav.credentials")} tools={document &&
      <Button variant="primary" disabled={readOnly} onClick={() => setAdding(true)}><Plus size={16} aria-hidden />{t("credentials.add")}</Button>}>
      <ProviderNavigation selected="credentials" />
      <Loaded result={credentials} permission="manage_credentials" rows={6}>
        {(items) => items.length
          ? <Table label={t("nav.credentials")} columns={columns} rows={items} rowKey={(item) => item.id} />
          : <Empty title={t("credentials.empty")} />}
      </Loaded>
      {adding && <AddCredential onClose={() => setAdding(false)} />}
    </Page>
  )
}

export function CredentialState({ item, upstream, now }: { item: CredentialView; upstream?: Upstream; now: number }) {
  const { t } = useTranslation()
  if (item.version === null) return <Status tone="fault">{t("credentials.notStored")}</Status>
  if (!item.enabled) return <Status tone="idle">{t("state.disabled")}</Status>
  const found = upstream ? problems(upstream, now) : []
  if (!upstream || !found.length) return <Status tone="clear">{t("state.enabled")}</Status>
  return (
    <Status tone={health(upstream, now)}>
      <ProblemText problem={found[0]!} />{found.length > 1 && ` ${t("providers.others", { count: found.length - 1 })}`}
    </Status>
  )
}

/** A credential belongs to a provider, so the first question is which one. */
function AddCredential({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const { document } = useDraft()
  const providers = document?.providers ?? []
  const [chosen, setChosen] = useState(providers[0]?.id ?? "")
  const [provider, setProvider] = useState<Provider | null>(providers.length === 1 ? providers[0]! : null)
  if (provider) return <CredentialDialog provider={provider} onClose={onClose} />
  return (
    <Dialog title={t("credentials.add")} onClose={onClose} onSubmit={() => setProvider(providers.find((item) => item.id === chosen) ?? null)} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      {providers.length > 0 && <Button type="submit" variant="primary">{t("providers.continue")}</Button>}
    </>}>
      {providers.length > 0 && <SelectField label={t("credentials.bind")} value={chosen} onChange={setChosen}
        options={providers.map((item) => ({ value: item.id, label: item.name || item.id }))} />}
      <p><Link to={setupPath()}>{t("providers.add")}</Link></p>
    </Dialog>
  )
}
