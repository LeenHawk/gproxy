import { useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import type { OAuthClient, OAuthClientAuth, OAuthClientSettings, OAuthFlow, OAuthScope } from "@/api/generated"
import { useAction } from "@/api/queries"
import { Button, Field, SelectField, TextField, Toggle } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { FieldSet, focusProblem, ListEntries } from "@/ui/entries"
import { SearchableSelect } from "@/ui/searchable-select"
import { ErrorText } from "@/ui/states"
import { toast } from "@/ui/toast"
import { useText } from "./text"

const TYPES: OAuthClientAuth[] = ["none", "client_secret_basic", "client_secret_post"]

/** What the gateway accepts, except for a few schemes it names itself. */
function redirectable(uri: string): boolean {
  if (!uri.includes("://") || /[\s*#\\]/.test(uri) || !URL.canParse(uri)) return false
  const { protocol, hostname } = new URL(uri)
  return protocol !== "http:" || ["127.0.0.1", "[::1]", "localhost"].includes(hostname)
}

export function AppForm({ app, onIssued, onClose }: {
  app?: OAuthClient
  onIssued: (name: string, secret: string) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const say = useText()
  const current = app?.settings
  const [name, setName] = useState(current?.name ?? "")
  const [id, setId] = useState("")
  const [auth, setAuth] = useState<OAuthClientAuth>(app?.auth ?? "none")
  const [flows, setFlows] = useState<OAuthFlow[]>(current?.flows.filter((flow) => flow !== "refresh_token") ?? ["authorization_code"])
  const [refresh, setRefresh] = useState(current?.flows.includes("refresh_token") ?? true)
  const [uris, setUris] = useState(current?.redirect_uris ?? [])
  const [scopes, setScopes] = useState<OAuthScope[]>(current?.scopes ?? ["inference", "models.read"])
  const [introspection, setIntrospection] = useState(current?.introspection ?? false)
  const [checked, setChecked] = useState(false)

  const browser = flows.includes("authorization_code")
  const lookup = auth !== "none" && introspection
  const refused = uris.find((uri) => !redirectable(uri))
  const problems = {
    id: id.trim() && !/^(?!\.{1,2}$)[\w.-]{1,128}$/.test(id.trim()) ? say("id_invalid") : undefined,
    flows: !flows.length && !lookup ? say("flows_missing") : undefined,
    redirects: !browser ? undefined
      : !uris.length ? say("redirects_missing")
      : refused !== undefined ? say("redirects_invalid", { uri: refused }) : undefined,
    scopes: flows.length && !scopes.length ? say("scopes_missing") : undefined,
  }
  const shown: Partial<typeof problems> = checked ? problems : {}

  const save = useAction(async () => {
    const settings: OAuthClientSettings = {
      name: name.trim(),
      redirect_uris: browser ? uris : [],
      flows: flows.length && refresh ? [...flows, "refresh_token"] : flows,
      scopes: flows.length ? scopes : [],
      introspection: lookup,
    }
    if (app) {
      await call("PUT /operator/oauth/clients/{id}", { path: { id: app.id }, body: settings })
      return null
    }
    const { secret } = await call("POST /operator/oauth/clients", { body: { id: id.trim() || null, auth, settings } })
    return secret
  }, ["oauth-clients"])
  const { busy, error, submit } = useSubmit(async () => {
    const secret = await save.mutateAsync()
    if (secret) onIssued(name.trim(), secret)
    else toast(say(app ? "saved" : "added", { name: name.trim() }))
  }, onClose)
  const taken = !app && error instanceof ApiError && error.kind === "conflict"

  return (
    <Dialog
      title={app ? say("edit_title", { name: app.settings.name }) : say("add")}
      onClose={onClose}
      onSubmit={() => {
        setChecked(true)
        if (Object.values(problems).some(Boolean)) focusProblem(document.querySelector("dialog[open]"))
        else submit()
      }}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary" busy={busy}>{app ? t("action.save") : say("add")}</Button>
      </>}
    >
      <TextField required maxLength={128} autoComplete="off" pattern=".*\S.*" label={say("name")} value={name} onChange={setName} />
      {!app && <>
        <TextField code label={say("client_id")} hint={say("id_hint")} error={shown.id ?? (taken ? say("id_taken") : undefined)} value={id} onChange={setId} />
        <SelectField searchable label={say("type")} hint={say("type_hint")} value={auth} onChange={(value) => setAuth(value as OAuthClientAuth)}
          options={TYPES.map((value) => ({ value, label: say(`type_${value}`) }))} />
      </>}
      <Field label={say("flows")} error={shown.flows}>
        {(field) => <SearchableSelect {...field} multiple label={say("flows")} value={flows} onChange={(value) => setFlows(value as OAuthFlow[])}
          options={[
            { value: "authorization_code", label: say("flow_authorization_code") },
            { value: "device_code", label: say("flow_device_code") },
          ]} />}
      </Field>
      {browser && (
        <FieldSet label={say("redirects")} hint={say("redirects_hint")} error={shown.redirects}>
          <ListEntries label={say("redirects")} value={uris.length ? uris : [""]} onChange={(value) => setUris(value ?? [])} />
        </FieldSet>
      )}
      {flows.length > 0 && <>
        <Field label={say("scopes")} error={shown.scopes}>
          {(field) => <SearchableSelect {...field} multiple label={say("scopes")} value={scopes} onChange={(value) => setScopes(value as OAuthScope[])}
            options={[
              { value: "inference", label: say("scope_inference") },
              { value: "models.read", label: say("scope_models_read") },
              { value: "mcp", label: say("scope_mcp") },
            ]} />}
        </Field>
        <Toggle label={say("refresh")} hint={say("refresh_hint")} checked={refresh} onChange={setRefresh} />
      </>}
      {auth !== "none" && <Toggle label={say("introspection")} hint={say("introspection_hint")} checked={introspection} onChange={setIntrospection} />}
      {!taken && <ErrorText error={error} />}
    </Dialog>
  )
}
