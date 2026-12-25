import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useDraft } from "@/lib/draft"
import { Button, NumberField, SelectField, TextField } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { SecretField } from "@/ui/entries"
import { ErrorText } from "@/ui/states"
import { editNetwork, nameProblem, proxyUrl, readProxy, SCHEMES, type ProxyForm, type Scheme } from "./model"
import { useSay } from "./text"

const LABELS: Record<Scheme, string> = { http: "HTTP", https: "HTTPS", socks5: "SOCKS5", socks5h: "SOCKS5h" }
const BLANK: ProxyForm = { scheme: "http", host: "", port: null, username: "", password: "" }

export interface EntryDialogProps {
  /** Without it the dialog adds an entry. */
  name?: string
  onSaved?: (name: string) => void
  onClose: () => void
}

/** The gateway encrypts the URL and returns only its address for the draft. */
export function ProxyDialog({ name: stored, onSaved, onClose }: EntryDialogProps) {
  const { t } = useTranslation()
  const say = useSay()
  const { document, edit } = useDraft()
  const proxies = document?.network.proxies ?? {}
  const [typed, setName] = useState("")
  const [form, setForm] = useState<ProxyForm>(() => {
    const address = stored === undefined ? null : readProxy(proxies[stored]?.address ?? "")
    return address ? { ...address, username: "", password: "" } : BLANK
  })
  const [checked, setChecked] = useState(false)
  const set = (next: Partial<ProxyForm>) => setForm((current) => ({ ...current, ...next }))
  const name = stored ?? typed.trim()
  const nameError = stored === undefined ? nameProblem("proxy", name, proxies, say) : undefined
  const url = proxyUrl(form)
  const { busy, error, submit } = useSubmit(async () => {
    if (!url) return
    const proxy = await call("POST /operator/proxies", { body: { url } })
    editNetwork(edit, (network) => ({ ...network, proxies: { ...network.proxies, [name]: proxy } }))
    onSaved?.(name)
  }, onClose)
  return (
    <Dialog title={stored === undefined ? say("add_proxy") : say("edit_named", { name: stored })} onClose={onClose}
      onSubmit={() => {
        setChecked(true)
        if (url && !nameError) submit()
      }}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
      </>}>
      {stored === undefined && <TextField label={say("name")} value={typed} onChange={setName} autoComplete="off" error={checked ? nameError : undefined} />}
      <div className="grid gap-4 sm:grid-cols-[7.5rem_minmax(0,1fr)_6.5rem]">
        <SelectField label={say("protocol")} value={form.scheme} options={SCHEMES.map((value) => ({ value, label: LABELS[value] }))}
          onChange={(scheme) => set({ scheme: scheme as Scheme })} />
        <TextField code label={say("host")} hint={say("host_hint")} error={checked && !url ? say("host_error") : undefined}
          value={form.host} onChange={(host) => set({ host })}
          onPaste={(event) => {
            const text = event.clipboardData.getData("text").trim()
            // `host:port`, with or without a sign-in, is a URL without its scheme.
            const pasted = readProxy(text.includes("://") ? text : /:\d+$/.test(text) ? `${form.scheme}://${text}` : "")
            if (!pasted) return
            event.preventDefault()
            set(pasted)
          }} />
        <NumberField required label={say("port")} min={1} max={65535} value={form.port} onChange={(port) => set({ port })} />
      </div>
      <div className="grid gap-4 sm:grid-cols-2">
        <TextField code label={say("username")} value={form.username} onChange={(username) => set({ username })} />
        <SecretField label={say("password")} value={form.password} onChange={(password) => set({ password })} />
      </div>
      {stored !== undefined && <p className="hint">{say("replace_hint")}</p>}
      <ErrorText error={error} />
    </Dialog>
  )
}
