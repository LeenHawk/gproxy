import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAccount, useAction } from "@/api/queries"
import type { Authorization } from "@/api/types"
import { useFormat } from "@/lib/format"
import { Button } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

const SCOPES = { inference: "authorizations.scopeInference", "models.read": "authorizations.scopeModels", mcp: "authorizations.scopeMcp" } as const

export function Scopes({ scopes }: { scopes: string[] }) {
  const { t } = useTranslation()
  return (
    <ul>
      {scopes.map((scope) => <li key={scope}>{scope in SCOPES ? t(SCOPES[scope as keyof typeof SCOPES]) : <code>{scope}</code>}</li>)}
    </ul>
  )
}

const nameOf = (app: Authorization) => app.client_name || app.client_id

/** The applications that act for the signed-in user. */
export function AuthorizationsPage() {
  const { t } = useTranslation()
  const format = useFormat()
  const account = useAccount()
  const result = useQuery({ queryKey: ["authorizations"], queryFn: ({ signal }) => call("GET /account/authorizations", { signal }) })
  const [revoking, setRevoking] = useState<Authorization | null>(null)
  const revoke = useAction((id: string) => call("DELETE /account/authorizations/{id}", { path: { id } }), ["authorizations"])
  const accountOf = (id: string | null) => id === null
    ? t("account.personal", { user: account.data?.account.user_id ?? "" })
    : account.data?.organizations.find(({ organization }) => organization.id === id)?.organization.name ?? id
  const columns: Column<Authorization>[] = [
    { id: "app", label: t("authorizations.app"), primary: true, sort: nameOf, cell: nameOf },
    { id: "scopes", label: t("authorizations.scopes"), cell: (app) => <Scopes scopes={app.scopes} /> },
    { id: "account", label: t("account.actAs"), cell: (app) => accountOf(app.organization_id) },
    {
      id: "created", label: t("authorizations.created"), numeric: true, sort: (app) => app.created_at_ms,
      cell: (app) => app.created_at_ms ? format.minute(app.created_at_ms) : "–",
    },
    { id: "expires", label: t("authorizations.expires"), numeric: true, sort: (app) => app.expires_at_ms, cell: (app) => format.minute(app.expires_at_ms) },
    { id: "actions", label: t("table.actions"), aside: true, cell: (app) => <Button onClick={() => setRevoking(app)}>{t("authorizations.revoke")}</Button> },
  ]
  return (
    <Page title={t("nav.authorizations")} note={t("authorizations.note")}>
      <Loaded result={result}>
        {(apps) => apps.length
          ? <Table label={t("nav.authorizations")} columns={columns} rows={apps} rowKey={(app) => app.id} />
          : <Empty title={t("authorizations.empty")} />}
      </Loaded>
      {revoking && (
        <Confirm danger title={t("authorizations.revokeTitle", { app: nameOf(revoking) })} action={t("authorizations.revoke")}
          onClose={() => setRevoking(null)}
          run={async () => {
            await revoke.mutateAsync(revoking.id)
            toast(t("authorizations.revoked", { app: nameOf(revoking) }))
          }}>
          <p>{t("authorizations.revokeBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}
