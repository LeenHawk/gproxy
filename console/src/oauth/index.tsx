import { useQuery } from "@tanstack/react-query"
import { Ban, KeyRound, Pencil, Plus, Power, PowerOff, Trash2 } from "lucide-react"
import { Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import type { OAuthClient } from "@/api/generated"
import { useAction } from "@/api/queries"
import { Actions, Button, CopyButton } from "@/ui/controls"
import { Confirm, SecretDialog } from "@/ui/dialog"
import { Facts, Section } from "@/ui/page"
import { Empty, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"
import { AllowedApps } from "@/pages/client-settings"
import { AppForm } from "./form"
import { useText } from "./text"

type Change = "enable" | "disable" | "revoke" | "delete"
type DialogState =
  | { kind: "add" }
  | { kind: "edit" | "secret"; app: OAuthClient }
  | { kind: Exclude<Change, "enable">; app: OAuthClient }
  | { kind: "issued"; name: string; secret: string }

const change = (kind: Change, id: string): Promise<void> => {
  const path = { id }
  switch (kind) {
    case "enable": return call("PUT /operator/oauth/clients/{id}/enabled", { path, body: { enabled: true } })
    case "disable": return call("PUT /operator/oauth/clients/{id}/enabled", { path, body: { enabled: false } })
    case "revoke": return call("POST /operator/oauth/clients/{id}/revoke", { path })
    case "delete": return call("DELETE /operator/oauth/clients/{id}", { path })
  }
}

/** The applications that can request tokens from this gateway. */
export function OAuthApps() {
  return <><Suspense fallback={<Loading />}><Apps /></Suspense><AllowedApps /></>
}

function Apps() {
  const { t } = useTranslation()
  const say = useText()
  const result = useQuery({
    queryKey: ["oauth-clients"],
    queryFn: ({ signal }) => call("GET /operator/oauth/clients", { signal }),
  })
  const [dialog, setDialog] = useState<DialogState | null>(null)
  // A finished dialog must not close the secret that it opened.
  const close = () => setDialog((current) => (current?.kind === "issued" ? current : null))
  const issued = (name: string, secret: string) => setDialog({ kind: "issued", name, secret })

  const apply = useAction(async ({ kind, app }: { kind: Change; app: OAuthClient }) => {
    await change(kind, app.id)
    toast(say(`${kind}_done`, { name: app.settings.name }))
  }, ["oauth-clients"])
  const replace = useAction((app: OAuthClient) =>
    call("POST /operator/oauth/clients/{id}/secret", { path: { id: app.id } }), ["oauth-clients"])

  const columns: Column<OAuthClient>[] = [
    { id: "name", label: say("name"), primary: true, sort: (app) => app.settings.name, cell: (app) => app.settings.name },
    {
      id: "id", label: say("client_id"),
      cell: (app) => <span className="inline-flex max-w-full items-center gap-1">
        <code className="min-w-0 [overflow-wrap:anywhere]">{app.id}</code><CopyButton value={app.id} />
      </span>,
    },
    { id: "type", label: say("type"), cell: (app) => say(`type_${app.auth}`) },
    {
      id: "scopes", label: say("scopes"),
      cell: (app) => app.settings.scopes.map((scope) => say(scope === "inference" ? "scope_inference" : scope === "mcp" ? "scope_mcp" : "scope_models_read")).join(", "),
    },
    {
      id: "state", label: say("state"), sort: (app) => Number(app.enabled),
      cell: (app) => <Status tone={app.enabled ? "clear" : "idle"}>{t(app.enabled ? "state.enabled" : "state.disabled")}</Status>,
    },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (app) => <Actions label={say("more", { name: app.settings.name })} items={[
        { icon: Pencil, label: say("edit"), onSelect: () => setDialog({ kind: "edit", app }) },
        ...(app.auth === "none" ? [] : [{ icon: KeyRound, label: say("secret"), onSelect: () => setDialog({ kind: "secret", app }) }]),
        app.enabled
          ? { icon: PowerOff, label: say("disable"), onSelect: () => setDialog({ kind: "disable", app }) }
          : {
              icon: Power, label: say("enable"),
              onSelect: () => apply.mutate({ kind: "enable", app }, {
                onError: (error) => toast(error instanceof ApiError && error.kind === "forbidden" ? t("error.forbidden") : error.message, "fault"),
              }),
            },
        { icon: Ban, label: say("revoke"), danger: true, onSelect: () => setDialog({ kind: "revoke", app }) },
        { icon: Trash2, label: say("delete"), danger: true, onSelect: () => setDialog({ kind: "delete", app }) },
      ]} />,
    },
  ]

  return (
    <Section title={say("title")} tools={
      <Button variant="primary" disabled={!result.data?.issuer} onClick={() => setDialog({ kind: "add" })}>
        <Plus size={16} aria-hidden />{say("add")}
      </Button>
    }>
      <Loaded result={result} permission="view_configuration">
        {({ issuer, clients }) => (
          <div className="grid gap-4">
            {issuer
              ? <Facts items={[[say("issuer"), <span key="issuer" className="inline-flex max-w-full items-center gap-1">
                  <code className="min-w-0 [overflow-wrap:anywhere]">{issuer}</code><CopyButton value={issuer} />
                </span>]]} />
              : <p><Status tone="caution">{say("unavailable")}</Status></p>}
            {clients.length
              ? <Table label={say("title")} columns={columns} rows={clients} rowKey={(app) => app.id} />
              : <Empty title={say("empty")} />}
          </div>
        )}
      </Loaded>
      {dialog?.kind === "add" && <AppForm onIssued={issued} onClose={close} />}
      {dialog?.kind === "edit" && <AppForm app={dialog.app} onIssued={issued} onClose={close} />}
      {dialog?.kind === "secret" && (
        <Confirm title={say("secret_title", { name: dialog.app.settings.name })} action={say("secret")} onClose={close}
          run={async () => {
            const { secret } = await replace.mutateAsync(dialog.app)
            if (secret) issued(dialog.app.settings.name, secret)
          }}>
          <p>{say("secret_body")}</p>
        </Confirm>
      )}
      {(dialog?.kind === "disable" || dialog?.kind === "revoke" || dialog?.kind === "delete") && (
        <Confirm danger title={say(`${dialog.kind}_title`, { name: dialog.app.settings.name })} action={say(dialog.kind)} onClose={close}
          run={() => apply.mutateAsync({ kind: dialog.kind, app: dialog.app })}>
          <p>{say(`${dialog.kind}_body`)}</p>
        </Confirm>
      )}
      {dialog?.kind === "issued" && (
        <SecretDialog title={say("issued", { name: dialog.name })} note={say("issued_note")} secret={dialog.secret} onClose={() => setDialog(null)} />
      )}
    </Section>
  )
}
