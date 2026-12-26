import { Pencil, Plus, Trash2 } from "lucide-react"
import { useMutation } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { ClientProxy, ConfigDocument, NetworkSettings } from "@/api/types"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { Button, Field, IconButton, Link, NumberField } from "@/ui/controls"
import { Confirm, Dialog } from "@/ui/dialog"
import { Panel } from "@/ui/provider-parts"
import { SecretField } from "@/ui/entries"
import { Quantity } from "@/ui/quantity"
import { ErrorText, Loaded } from "@/ui/states"
import { useExits } from "./exit"
import { CHANNEL, describeProfile, editNetwork, references, sortedNames } from "./model"
import { ProfileDialog } from "./profile-dialog"
import { useSay } from "./text"

export function Settings() {
  const { config, document, edit, readOnly } = useDraft()
  const say = useSay()
  const format = useFormat()
  const [dialog, setDialog] = useState<{ name?: string } | null>(null)
  const [removing, setRemoving] = useState<string | null>(null)
  if (!document) return <Loaded result={config} permission="view_configuration" rows={6}>{() => null}</Loaded>
  const { network } = document
  const selected = network.defaults.profile ?? CHANNEL
  const choose = (name: string) => editNetwork(edit, current => ({
    ...current, defaults: name === CHANNEL ? {} : { profile: name },
  }))
  return (
    <fieldset className="plain max-w-5xl" disabled={readOnly}>
      <GlobalProxy network={network} edit={edit} />
      <Panel title={say("profiles")} className="mt-6" tools={
        <Button onClick={() => setDialog({})}><Plus aria-hidden data-icon="inline-start" />{say("add_profile")}</Button>
      }>
        <fieldset className="border-t border-border">
          <legend className="sr-only">{say("defaults")}</legend>
          {[CHANNEL, ...sortedNames(network.profiles)].map(name => {
            const builtIn = name === CHANNEL
            const profile = network.profiles[name]
            return (
              <div key={name} className="flex min-h-14 items-center gap-2 border-b border-border py-2">
                <label className="flex min-w-0 cursor-pointer items-center gap-3 py-1">
                  <input type="radio" name="default-client" className="size-4 shrink-0 accent-primary"
                    checked={name === selected} onChange={() => choose(name)} />
                  <span className="min-w-0 [overflow-wrap:anywhere]">
                    <span className="font-medium">{builtIn ? say("default_client") : name}</span>
                    {name === selected && <span className="ml-2 text-sm text-muted-foreground">{say("global")}</span>}
                    {profile && <span className="block text-sm text-muted-foreground">{describeProfile(profile, say, format)}</span>}
                  </span>
                </label>
                <div className="ml-auto flex shrink-0">
                  <IconButton icon={Pencil} label={say("edit_named", { name: builtIn ? say("default_client") : name })} onClick={() => setDialog({ name })} />
                  {!builtIn && <IconButton icon={Trash2} label={say("remove_title", { name })} onClick={() => setRemoving(name)} />}
                </div>
              </div>
            )
          })}
        </fieldset>
      </Panel>
      <details className="fold mt-5">
        <summary>{say("cache")}</summary>
        <div className="form-grid pt-2">
          <NumberField min={1} label={say("max_clients")} value={network.max_clients}
            onChange={value => { if (value) editNetwork(edit, current => ({ ...current, max_clients: value })) }} />
          <Quantity kind="time" label={say("client_idle")} value={network.client_idle_secs}
            onChange={value => { if (value) editNetwork(edit, current => ({ ...current, client_idle_secs: value })) }} />
        </div>
      </details>
      {dialog && <ProfileDialog name={dialog.name} onClose={() => setDialog(null)} />}
      {removing && <Remove name={removing} document={document} edit={edit} onClose={() => setRemoving(null)} />}
    </fieldset>
  )
}

/** For every connection whose client profile has no proxy of its own. */
function GlobalProxy({ network, edit }: { network: NetworkSettings; edit: Edit }) {
  const say = useSay()
  const stored = typeof network.proxy === "object" ? network.proxy.explicit : undefined
  const [custom, setCustom] = useState(false)
  const [url, setUrl] = useState("")
  const address = url.trim()
  const mode = stored || custom ? "explicit" : network.proxy as "direct" | "system"
  const set = (proxy: ClientProxy) => editNetwork(edit, current => ({ ...current, proxy }))
  const exits = useExits(address || mode === "explicit" && !stored ? { url: address } : { proxy: network.proxy })
  const save = useMutation({
    mutationFn: (value: string) => call("POST /operator/proxies", { body: { url: value } }),
    onSuccess: (explicit, value) => {
      exits.saved(value, { explicit })
      set({ explicit })
      setUrl("")
    },
  })
  const commit = () => {
    if (address && !save.isPending) save.mutate(address)
  }
  return (
    <Panel title={say("global_proxy")}>
      <form className={`grid gap-4 border-t border-border pt-4${stored ? " saved" : ""}`} onBlur={event => { if (event.target instanceof HTMLInputElement) commit() }}
        onSubmit={event => {
          event.preventDefault()
          commit()
        }}>
        <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">
          <Field label={say("proxy")}>
            {field => <div className="with-action">
              <select {...field} value={mode} onChange={event => {
                const next = event.target.value
                setCustom(next === "explicit")
                if (next === "explicit") return
                setUrl("")
                set(next as "direct" | "system")
              }}>
                {(["system", "explicit", "direct"] as const).map(value => <option key={value} value={value}>{say(value)}</option>)}
              </select>
              {exits.button}
            </div>}
          </Field>
          {mode === "explicit" && <SecretField label={say("address")} value={url} onChange={setUrl}
            placeholder={stored?.address ?? "http://127.0.0.1:8080"} />}
        </div>
        <ErrorText error={save.error} />
        {exits.result}
      </form>
    </Panel>
  )
}

function Remove({ name, document, edit, onClose }: { name: string; document: ConfigDocument; edit: Edit; onClose: () => void }) {
  const { t } = useTranslation()
  const say = useSay()
  const used = references(document, name, say)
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
  const remove = async () => editNetwork(edit, current => {
    const { [name]: _, ...profiles } = current.profiles
    return { ...current, profiles }
  })
  return (
    <Confirm danger title={say("remove_title", { name })} action={say("remove")} run={remove} onClose={onClose}>
      <p>{say("remove_body")}</p>
    </Confirm>
  )
}
