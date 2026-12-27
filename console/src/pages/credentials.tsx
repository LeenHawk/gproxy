import { ListPlus, Plus } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useCredentials, useUpstreams } from "@/api/queries"
import type { CredentialView } from "@/api/types"
import { useNames } from "@/lib/credentials"
import { useDraft } from "@/lib/draft"
import { to } from "@/lib/router"
import { ChannelIcon } from "@/ui/channel-icon"
import { Button, Link, SelectField } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { CredentialPage, CredentialState } from "./credential"
import { Cycles } from "./cycles"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { CredentialDialog } from "./credential-dialog"
import { CredentialImport } from "./credential-import"
import { ProviderNavigation } from "@/ui/provider-parts"
import { setupPath } from "./setup"

export function CredentialsPage() {
  const { t } = useTranslation()
  const names = useNames()
  const credentials = useCredentials()
  const upstreams = useUpstreams()
  const { document, readOnly } = useDraft()
  const [adding, setAdding] = useState<"one" | "many" | null>(null)
  const [details, setDetails] = useState<string | null>(null)
  const states = new Map(upstreams.data?.map((item) => [item.credential_id, item]))
  const columns: Column<CredentialView>[] = [
    {
      id: "id", label: t("filter.credential_id"), primary: true, sort: (item) => names.credential(item.id),
      cell: ({ id }) => {
        const name = names.credential(id)
        return <>
          <button type="button" className="link" onClick={() => setDetails(id)}>{name}</button>
          {name !== id && <small className="block font-normal text-muted-foreground">{id}</small>}
        </>
      },
    },
    { id: "state", label: t("credentials.state"), cell: (item) => <CredentialState item={item} upstream={states.get(item.id)} now={upstreams.dataUpdatedAt} /> },
    { id: "providers", label: t("nav.providers"), cell: (item) => <span className="flex flex-wrap gap-2">
      {item.providers.map(id => <Link key={id} to={to("providers", id)}>{names.provider(id)}</Link>)}
    </span> },
    { id: "version", label: t("credentials.version"), numeric: true, cell: (item) => item.version ?? "–", sort: (item) => item.version },
  ]
  return (
    <Page title={t("nav.credentials")} tools={document && <>
      <Button disabled={readOnly} onClick={() => setAdding("many")}><ListPlus size={16} aria-hidden />{t("credentialImport.title")}</Button>
      <Button variant="primary" disabled={readOnly} onClick={() => setAdding("one")}><Plus size={16} aria-hidden />{t("credentials.add")}</Button>
    </>}>
      <ProviderNavigation selected="credentials" />
      <Loaded result={credentials} permission="manage_credentials" rows={6}>
        {(items) => {
          const rows = items.filter((item) => item.providers.length > 0)
          return rows.length
            ? <Table opens label={t("nav.credentials")} columns={columns} rows={rows} rowKey={(item) => item.id} />
            : <Empty title={t("credentials.empty")} />
        }}
      </Loaded>
      <Cycles />
      {details && <CredentialPage id={details} onClose={() => setDetails(null)} />}
      {adding && <AddCredential many={adding === "many"} onClose={() => setAdding(null)} />}
    </Page>
  )
}

/** A credential belongs to a provider, so the first question is which one. */
function AddCredential({ many, onClose }: { many: boolean; onClose: () => void }) {
  const { t } = useTranslation()
  const { document } = useDraft()
  const providers = document?.providers ?? []
  const [chosen, setChosen] = useState(providers[0]?.id ?? "")
  const provider = providers.find(item => item.id === chosen) ?? providers[0]
  if (!provider) return (
    <Dialog title={t(many ? "credentialImport.title" : "credentials.add")} onClose={onClose}>
      <Link to={setupPath()}>{t("providers.add")}</Link>
    </Dialog>
  )
  // Changing the destination starts a clean form, including its secret and generated ID.
  const Form = many ? CredentialImport : CredentialDialog
  return <Form key={provider.id} provider={provider} onClose={onClose}
    picker={<SelectField searchable label={t("credentials.bind")} value={provider.id} onChange={setChosen}
      options={providers.map(item => ({
        value: item.id, label: item.name && item.name !== item.id ? `${item.name} · ${item.id}` : item.id,
        icon: <ChannelIcon id={item.channel} size={18} />,
      }))} />} />
}
