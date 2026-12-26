import { useQuery } from "@tanstack/react-query"
import { Pencil, Plus, Trash2 } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { ClientSettings, OAuthClient, RedactedNames } from "@/api/generated"
import { useUsers } from "@/api/queries"
import type { ConfigDocument } from "@/api/types"
import { equal } from "@/lib/document"
import { useDraft, type Edit } from "@/lib/draft"
import { Button, Field, IconButton, SelectField } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { FieldSet, ListEntries, RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { SearchableSelect } from "@/ui/searchable-select"
import { Table } from "@/ui/table"
import { ErrorText } from "@/ui/states"

interface Props {
  document: ConfigDocument
  edit: Edit
}

/** Its rows start again when the draft changes elsewhere, such as when it is discarded. */
function DraftList({ label, hint, value, onChange }: {
  label: string; hint?: string; value: string[]; onChange: (value: string[]) => void
}) {
  const [state, setState] = useState({ sent: value, key: 0 })
  if (!equal(state.sent, value)) setState({ sent: value, key: state.key + 1 })
  return (
    <FieldSet label={label} hint={hint}>
      <ListEntries key={state.key} label={label} value={value} onChange={(next = []) => {
        setState({ ...state, sent: next })
        onChange(next)
      }} />
    </FieldSet>
  )
}

const editClients = (edit: Edit, next: Partial<ClientSettings>) =>
  edit((current) => ({ ...current, clients: { ...current.clients, ...next } }))

export function ClientAccess({ document, edit }: Props) {
  const { t } = useTranslation()
  return (
    <Section title={t("clients.title")}>
      <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">
        {(["trusted_proxies", "cors_origins", "forward_headers"] as const).map((name) => (
          <DraftList key={name} label={t(`clients.${name}`)} hint={t(`clients.${name}_hint`)} value={document.clients[name]}
            onChange={(value) => editClients(edit, { [name]: value })} />
        ))}
      </div>
    </Section>
  )
}

export function LogRedaction({ document, edit }: Props) {
  const { t } = useTranslation()
  const set = (next: Partial<RedactedNames>) =>
    edit((current) => ({ ...current, redaction: { ...current.redaction, ...next } }))
  return (
    <Section title={t("clients.redaction")} note={t("clients.redactionNote")}>
      <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">
        {(["request_headers", "response_headers", "query_parameters"] as const).map((name) => (
          <DraftList key={name} label={t(`clients.${name}`)} value={document.redaction[name]}
            onChange={(value) => set({ [name]: value })} />
        ))}
      </div>
    </Section>
  )
}

const appOptions = (apps: OAuthClient[], chosen: string[]) => {
  const names = new Map(apps.map((app) => [app.id, app.settings.name]))
  return [...new Set([...names.keys(), ...chosen])].map((value) => ({ value, label: names.get(value) ?? value }))
}

/** Which OAuth applications users may let act for them. */
export function AllowedApps() {
  const { t } = useTranslation()
  const { document, edit, readOnly } = useDraft()
  const users = useUsers()
  const apps = useQuery({ queryKey: ["oauth-clients"], queryFn: ({ signal }) => call("GET /operator/oauth/clients", { signal }) })
  const [editing, setEditing] = useState<string | null>(null)
  if (!document) return null
  const allowed = document.clients.oauth_clients
  const clients = apps.data?.clients ?? []
  const set = (next: Partial<typeof allowed>) =>
    edit((current) => ({ ...current, clients: { ...current.clients, oauth_clients: { ...current.clients.oauth_clients, ...next } } }))
  const userName = (id: string) => users.data?.find((user) => user.id === id)?.username ?? id
  const names = (ids: string[]) => ids.length
    ? appOptions(clients, ids).filter(({ value }) => ids.includes(value)).map(({ label }) => label).join(", ")
    : t("clients.none")
  return (
    <fieldset className="plain" disabled={readOnly}>
      <Section title={t("clients.apps")} note={t("clients.appsNote")} tools={
        <Button onClick={() => setEditing("")}><Plus size={16} aria-hidden />{t("clients.addUser")}</Button>
      }>
        <div className="stack">
          <RadioEntries label={t("clients.everyone")} value={allowed.everyone ? "chosen" : "all"}
            options={[{ value: "all", label: t("clients.all") }, { value: "chosen", label: t("clients.chosen") }]}
            onChange={(value) => set({ everyone: value === "all" ? null : [] })} />
          {allowed.everyone && (
            <Field label={t("clients.chosenApps")}>
              {(field) => <SearchableSelect {...field} multiple label={t("clients.chosenApps")} value={allowed.everyone ?? []}
                options={appOptions(clients, allowed.everyone ?? [])} onChange={(everyone) => set({ everyone })} />}
            </Field>
          )}
          {Object.keys(allowed.users).length > 0 && (
            <Table label={t("clients.perUser")} rows={Object.entries(allowed.users)} rowKey={([id]) => id} columns={[
              { id: "user", label: t("filter.user_id"), primary: true, cell: ([id]) => userName(id) },
              { id: "apps", label: t("clients.chosenApps"), cell: ([, ids]) => names(ids) },
              {
                id: "actions", label: t("table.actions"), aside: true,
                cell: ([id]) => <>
                  <IconButton icon={Pencil} label={t("clients.editUser", { name: userName(id) })} onClick={() => setEditing(id)} />
                  <IconButton icon={Trash2} label={t("clients.removeUser", { name: userName(id) })} onClick={() => {
                    const { [id]: _, ...rest } = allowed.users
                    set({ users: rest })
                  }} />
                </>,
              },
            ]} />
          )}
        </div>
      </Section>
      {editing !== null && (
        <UserApps user={editing} value={allowed.users[editing] ?? []} clients={clients}
          users={(users.data ?? []).filter(({ id }) => id === editing || !(id in allowed.users)).map(({ id, username }) => ({ value: id, label: username ?? id }))}
          onSave={(id, ids) => set({ users: { ...allowed.users, [id]: ids } })} onClose={() => setEditing(null)} />
      )}
    </fieldset>
  )
}

function UserApps({ user, value, clients, users, onSave, onClose }: {
  user: string
  value: string[]
  clients: OAuthClient[]
  users: { value: string; label: string }[]
  onSave: (user: string, apps: string[]) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const [chosen, setChosen] = useState(user)
  const [apps, setApps] = useState(value)
  const { busy, error, submit } = useSubmit(() => onSave(chosen, apps), onClose)
  return (
    <Dialog title={t(user ? "clients.perUser" : "clients.addUser")} onClose={onClose}
      onSubmit={submit}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary" busy={busy} disabled={!chosen}>{t("action.save")}</Button>
      </>}>
      <SelectField searchable label={t("filter.user_id")} value={chosen} disabled={!!user} options={users} onChange={setChosen} />
      <Field label={t("clients.chosenApps")} hint={t("clients.userHint")}>
        {(field) => <SearchableSelect {...field} multiple label={t("clients.chosenApps")} value={apps} options={appOptions(clients, apps)} onChange={setApps} />}
      </Field>
      <ErrorText error={error} />
    </Dialog>
  )
}
