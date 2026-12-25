import { Plus } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument } from "@/api/types"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { Button, Link, Menu, NumberField } from "@/ui/controls"
import { Confirm, Dialog } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { Quantity } from "@/ui/quantity"
import { Loaded } from "@/ui/states"
import { Table } from "@/ui/table"
import { BindingField } from "./binding-field"
import { defined, describeProfile, editNetwork, entriesOf, references, sortedNames, type Axis } from "./model"
import { ProfileDialog } from "./profile-dialog"
import { ProxyDialog } from "./proxy-dialog"
import { useSay } from "./text"

export function Settings() {
  const { config, document, edit, readOnly } = useDraft()
  const say = useSay()
  const format = useFormat()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  const { network } = document
  const shared = { document, edit, readOnly }
  return (
    <fieldset className="plain" disabled={readOnly}>
      <Section title={say("defaults")}>
        <div className="grid gap-x-6 gap-y-4 md:grid-cols-2">
          {(["proxy", "profile"] as const).map((axis) => (
            <BindingField key={axis} axis={axis} network={network} binding={network.defaults} onChange={(value) =>
              editNetwork(edit, (current) => ({ ...current, defaults: defined({ ...current.defaults, [axis]: value }) }))} />
          ))}
        </div>
      </Section>
      <Entries {...shared} axis="proxy" title={say("proxies")} add={say("add_proxy")} empty={say("no_proxies")} detail={say("address")}
        cell={(name) => <code>{network.proxies[name]?.address}</code>} />
      <Entries {...shared} axis="profile" title={say("profiles")} add={say("add_profile")} empty={say("no_profiles")} detail={say("settings")}
        cell={(name) => <span className="wrap">{describeProfile(network.profiles[name] ?? {}, say, format)}</span>} />
      <Section title={say("cache")}>
        <div className="form-grid">
          <NumberField min={1} label={say("max_clients")} value={network.max_clients}
            onChange={(value) => { if (value) editNetwork(edit, (current) => ({ ...current, max_clients: value })) }} />
          <Quantity kind="time" label={say("client_idle")} value={network.client_idle_secs}
            onChange={(value) => { if (value) editNetwork(edit, (current) => ({ ...current, client_idle_secs: value })) }} />
        </div>
      </Section>
    </fieldset>
  )
}

interface EntriesProps {
  axis: Axis
  document: ConfigDocument
  edit: Edit
  readOnly: boolean
  title: string
  add: string
  empty: string
  /** Heads the column of `cell`. */
  detail: string
  cell: (name: string) => ReactNode
}

function Entries({ axis, document, edit, readOnly, title, add, empty, detail, cell }: EntriesProps) {
  const say = useSay()
  const format = useFormat()
  const [dialog, setDialog] = useState<{ name?: string } | null>(null)
  const [removing, setRemoving] = useState<string | null>(null)
  const names = sortedNames(entriesOf(document.network, axis))
  const Editor = axis === "proxy" ? ProxyDialog : ProfileDialog
  return (
    <Section title={title} tools={<Button onClick={() => setDialog({})}><Plus size={16} aria-hidden data-icon="inline-start" />{add}</Button>}>
      {names.length === 0 ? <p className="text-muted-foreground">{empty}</p> : (
        <Table label={title} rows={names} rowKey={(name) => name} columns={[
          { id: "name", label: say("name"), primary: true, cell: (name) => <button type="button" className="link font-medium" onClick={() => setDialog({ name })}>{name}</button> },
          { id: "detail", label: detail, cell },
          { id: "used", label: say("used"), numeric: true, cell: (name) => format.number(references(document, axis, name, say).length) },
          {
            id: "actions", label: "", aside: true,
            cell: (name) => <Menu label={say("actions", { name })} items={[
              { label: say("edit"), disabled: readOnly, onSelect: () => setDialog({ name }) },
              { label: say("remove"), danger: true, disabled: readOnly, onSelect: () => setRemoving(name) },
            ]} />,
          },
        ]} />
      )}
      {dialog && <Editor name={dialog.name} onClose={() => setDialog(null)} />}
      {removing !== null && <Remove axis={axis} name={removing} document={document} edit={edit} onClose={() => setRemoving(null)} />}
    </Section>
  )
}

/** An entry in use stays, because removing it could send requests another way. */
function Remove({ axis, name, document, edit, onClose }: { axis: Axis; name: string; document: ConfigDocument; edit: Edit; onClose: () => void }) {
  const { t } = useTranslation()
  const say = useSay()
  const used = references(document, axis, name, say)
  if (used.length) {
    return (
      <Dialog alert title={say("in_use_title", { name })} onClose={onClose} footer={<Button onClick={onClose}>{t("action.close")}</Button>}>
        <p>{say("in_use_body")}</p>
        <ul className="border-t border-border">
          {used.map(({ label, to }) => (
            <li key={`${to} ${label}`} className="border-b border-border py-2 [overflow-wrap:anywhere]">{to ? <Link to={to}>{label}</Link> : label}</li>
          ))}
        </ul>
      </Dialog>
    )
  }
  const remove = async () => editNetwork(edit, (network) => {
    const key = axis === "proxy" ? "proxies" : "profiles"
    const { [name]: _, ...rest } = network[key]
    return { ...network, [key]: rest }
  })
  return (
    <Confirm danger title={say("remove_title", { name })} action={say("remove")} run={remove} onClose={onClose}>
      <p>{say("remove_body")}</p>
    </Confirm>
  )
}
