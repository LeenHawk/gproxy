import { useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { ClientProfile } from "@/api/types"
import { useDraft } from "@/lib/draft"
import { Button, Field, NumberField, SelectField, TextField } from "@/ui/controls"
import { SecretField } from "@/ui/entries"
import { ErrorText } from "@/ui/states"
import { Dialog, useSubmit } from "@/ui/dialog"
import { useExits } from "./exit"
import { CUSTOM, identityProblem, PRESET, pretty, prettySource } from "./identity"
import { BACKENDS, CHANNEL, defined, editNetwork, ENCODINGS, nameProblem } from "./model"
import { useSay, type Say } from "./text"

interface EntryDialogProps {
  name?: string
  onSaved?: (name: string) => void
  onClose: () => void
}

type ProxyMode = "channel" | "direct" | "system" | "explicit"
type Identity = "channel" | "off" | "json"
type Numbers = "connect_timeout_ms" | "pool_idle_timeout_ms" | "pool_max_idle_per_host"

export function ProfileDialog({ name: stored, onSaved, onClose }: EntryDialogProps) {
  const { t } = useTranslation()
  const say = useSay()
  const { document, edit } = useDraft()
  const profiles = document?.network.profiles ?? {}
  const [typed, setName] = useState("")
  const [profile, setProfile] = useState<ClientProfile>(() => (stored === undefined ? {} : profiles[stored] ?? {}))
  const existing = typeof profile.proxy === "object" ? profile.proxy.explicit : undefined
  const [mode, setMode] = useState<ProxyMode>(typeof profile.proxy === "string" ? profile.proxy : existing ? "explicit" : "channel")
  const [url, setUrl] = useState("")
  const [original] = useState(() => (profile.emulation === undefined || profile.emulation === "null" ? "" : prettySource(profile.emulation)))
  const [identity, setIdentity] = useState<Identity>(profile.emulation === undefined ? "channel" : profile.emulation === "null" ? "off" : "json")
  const [json, setJson] = useState(original)
  const [checked, setChecked] = useState(false)

  const set = (next: ClientProfile) => setProfile((current) => ({ ...current, ...next }))
  const name = stored ?? typed.trim()
  const nameError = stored === undefined ? nameProblem(name, profiles, say) : undefined
  const jsonError = useJsonError(identity === "json" ? json : "null", say)

  const address = url.trim()
  const exits = useExits(mode === "explicit" ? address || !existing ? { url: address } : { proxy: { explicit: existing } }
    : { proxy: mode === "channel" ? document?.network.proxy ?? "direct" : mode })
  const { busy, error, submit } = useSubmit(async () => {
    let proxy: ClientProfile["proxy"]
    if (mode === "explicit") {
      const explicit = existing && !address ? existing : await call("POST /operator/proxies", { body: { url: address } })
      proxy = { explicit }
    } else if (mode !== "channel") proxy = mode
    const emulation = identity === "channel" ? undefined
      : identity === "off" ? "null"
        // Untouched text keeps its stored form, so saving it again changes nothing.
        : json === original ? profile.emulation : JSON.stringify(JSON.parse(json))
    const next = defined({ ...profile, proxy, emulation })
    editNetwork(edit, (network) => ({ ...network, profiles: Object.fromEntries(Object.entries({ ...network.profiles, [name]: next })
      .filter(([key, item]) => key !== CHANNEL || Object.keys(item).length)) }))
    onSaved?.(name)
  }, onClose)
  const save = () => {
    setChecked(true)
    if (!nameError && !jsonError && !busy) submit()
  }

  const unset = { value: "", label: say("channel_default") }
  const number = (key: Numbers) => ({
    max: 2 ** 32 - 1, placeholder: say("channel_default"), value: profile[key] ?? null,
    onChange: (value: number | null) => set({ [key]: value ?? undefined }),
  })
  return (
    <Dialog wide title={stored === undefined ? say("add_profile") : say("edit_named", { name: stored === CHANNEL ? say("default_client") : stored })} onClose={onClose} onSubmit={save}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
      </>}>
      {stored === undefined && <TextField label={say("name")} value={typed} onChange={setName} autoComplete="off" error={checked ? nameError : undefined} />}
      <Field label={say("proxy")}>
        {field => <div className="with-action">
          <select {...field} value={mode} onChange={event => setMode(event.target.value as ProxyMode)}>
            <option value="channel">{say("follow_global")}</option>
            {(["direct", "system", "explicit"] as const).map(value => <option key={value} value={value}>{say(value)}</option>)}
          </select>
          {exits.button}
        </div>}
      </Field>
      {mode === "explicit" && <SecretField label={say("address")} value={url} onChange={setUrl}
        required={!existing} placeholder={existing?.address ?? "http://127.0.0.1:8080"}
        hint={existing ? say("keep_url") : "HTTP · HTTPS · SOCKS4 · SOCKS4a · SOCKS5 · SOCKS5h"} />}
      {exits.result}
      <ErrorText error={error} />
      <details className="fold" open={jsonError && checked ? true : undefined}>
        <summary>{t("advanced.mode")}</summary>
        <Group title={say("transport")}>
          <SelectField label={say("backend")} hint={profile.backend === "reqwest_native" ? say("backend_native") : undefined}
            value={profile.backend ?? ""} options={[unset, ...Object.entries(BACKENDS).map(([value, label]) => ({ value, label }))]}
            onChange={(value) => set({ backend: (value || undefined) as ClientProfile["backend"] })} />
          <SelectField label={say("retry")} hint={profile.retry === "default" ? say("retry_hint") : undefined} value={profile.retry ?? ""}
            options={[unset, { value: "never", label: say("retry_never") }, { value: "default", label: say("retry_default") }]}
            onChange={(value) => set({ retry: (value || undefined) as ClientProfile["retry"] })} />
          <SelectField label={say("identity")} value={identity} onChange={(value) => setIdentity(value as Identity)} options={[
            { value: "channel", label: say("channel_default") },
            { value: "off", label: say("identity_off") },
            { value: "json", label: say("identity_custom") },
          ]} />
        </Group>
        {identity === "json" && <IdentityEditor value={json} onChange={setJson} error={checked ? jsonError : undefined}
          hint={profile.backend && profile.backend !== "wreq" ? say("identity_backend") : undefined} />}
        <Group title={say("pool")}>
          <NumberField min={1} label={say("connect_timeout")} {...number("connect_timeout_ms")} />
          <NumberField label={say("idle_timeout")} hint={say("reuse_hint")} {...number("pool_idle_timeout_ms")} />
          <NumberField label={say("idle_per_host")} hint={say("reuse_hint")} {...number("pool_max_idle_per_host")} />
        </Group>
        <Group title={say("decompression")} narrow>
          {ENCODINGS.map((key) => (
            <SelectField key={key} label={key} value={profile[key] === undefined ? "" : profile[key] ? "on" : "off"}
              options={[unset, { value: "on", label: say("on") }, { value: "off", label: say("off") }]}
              onChange={(value) => set({ [key]: value ? value === "on" : undefined })} />
          ))}
        </Group>
      </details>
    </Dialog>
  )
}

function Group({ title, narrow, children }: { title: string; narrow?: boolean; children: ReactNode }) {
  return (
    <section className="settings-group">
      <h3>{title}</h3>
      <div className={narrow ? "form-grid narrow" : "form-grid"}>{children}</div>
    </section>
  )
}

function useJsonError(source: string, say: Say): string | undefined {
  const { t } = useTranslation()
  try {
    const field = identityProblem(source)
    return field === null ? undefined : field === "headers" ? say("identity_headers") : say("identity_field", { field })
  } catch (reason) {
    return t("document.syntax", { reason: (reason as Error).message })
  }
}

function IdentityEditor({ value, onChange, error, hint }: { value: string; onChange: (value: string) => void; error?: string; hint?: string }) {
  const say = useSay()
  const area = useRef<HTMLTextAreaElement>(null)
  const insert = (example: object) => {
    onChange(pretty(example))
    area.current?.focus()
  }
  return (
    <div className="editor-small">
      <Field label={say("identity_json")} hint={hint} error={error}>
        {(field) => <textarea {...field} ref={area} className="code" rows={Math.min(18, Math.max(6, value.split("\n").length + 1))}
          spellCheck={false} autoCapitalize="none" value={value} onChange={(event) => onChange(event.target.value)} />}
      </Field>
      {!value.trim() && <div className="actions">
        <Button onClick={() => insert(PRESET)}>{say("insert_preset")}</Button>
        <Button onClick={() => insert(CUSTOM)}>{say("insert_custom")}</Button>
      </div>}
    </div>
  )
}
