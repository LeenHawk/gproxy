import { KeyRound, Upload } from "lucide-react"
import { useMemo, useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import type { Channel } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { useLabel, spoken } from "@/lib/label"
import {
  cookieHeader, createFederationKey, fieldsOf, isKind, methodsOf, partIssue, readFile, type Kind, type Method, type Part,
} from "@/lib/material"
import type { Secret } from "@/lib/profiles"
import { useFlows } from "@/lib/login"
import { useStore } from "@/lib/store"
import { Button, CopyButton, Field, SelectField, TextField } from "./controls"
import { RadioEntries, SecretField } from "./entries"

export interface Entered {
  method: string
  flow: string
  /** Kept per method, so trying another one loses nothing. */
  values: Record<string, Record<string, string>>
}

export const NOTHING_ENTERED: Entered = { method: "", flow: "", values: {} }

const RAW: Method = { id: "raw", parts: [] }
/** Generic profiles take one text, which they send as a key. */
const PLAIN: Kind = { id: "plain", parts: [{ name: "api_key", required: true, secret: true, long: false, extra: false }] }

const available = (channel: Channel | null, raw: boolean, signIn: boolean): Method[] =>
  channel ? [...methodsOf(channel).filter((method) => signIn || isKind(method)), ...(raw ? [RAW] : [])] : [PLAIN]

/** Some vendors have a name of their own for a kind of credential. */
export function useKindName() {
  const text = useLabel()
  return (channel: Channel | null, id: string) => text(`credentialKind.${channel?.id}_${id}`, text(`credentialKind.${id}`, spoken(id)))
}

/** With nothing marked required, one of the secrets is still needed. */
const lacksSecret = (kind: Kind, values: Record<string, string>) =>
  !kind.parts.some((part) => part.required) && !kind.parts.some((part) => part.secret && values[part.name]?.trim())

type Ready = { flow: string } | { secret: Secret }

/** Null while something is missing or malformed. */
export function readyMaterial(channel: Channel | null, entered: Entered, defaultFlow: string, signIn = true): Ready | null {
  const methods = available(channel, true, signIn)
  const method = methods.find((item) => item.id === entered.method) ?? methods[0]!
  if (!isKind(method)) return { flow: entered.flow || defaultFlow }
  const values = entered.values[method.id] ?? {}
  if (method.id === "raw") return values.raw?.trim() ? { secret: { channel: channel?.id ?? null, secret: values.raw.trim() } } : null
  if (method.parts.some((part) => partIssue(channel?.id ?? "", part, values[part.name] ?? ""))) return null
  if (lacksSecret(method, values)) return null
  const fields = fieldsOf(method, values)
  return { secret: channel ? { channel: channel.id, auth_kind: method.id, fields } : { channel: null, secret: fields.api_key ?? "" } }
}

/** How the gateway gets an account of this vendor. A null channel is a generic profile. */
export function MaterialForm({ channel, entered, onChange, checked, signIn = true }: {
  channel: Channel | null
  entered: Entered
  onChange: (entered: Entered) => void
  checked: boolean
  /** False without a profile that could run a sign-in. */
  signIn?: boolean
}) {
  const { t } = useTranslation()
  const text = useLabel()
  const kindName = useKindName()
  const raw = useStore(advanced)
  const flows = useFlows(channel)
  const methods = useMemo(() => available(channel, raw, signIn), [channel, raw, signIn])
  const method = methods.find((item) => item.id === entered.method) ?? methods[0]
  if (!method) return <p className="hint">{t("material.none")}</p>
  const values = entered.values[method.id] ?? {}
  const set = (next: Record<string, string>) => onChange({ ...entered, method: method.id, values: { ...entered.values, [method.id]: { ...values, ...next } } })
  const describe = ({ id }: Method) => ({
    value: id,
    label: kindName(channel, id),
    hint: text(`credentialKindHint.${channel?.id}_${id}`, text(`credentialKindHint.${id}`, "")),
  })
  const about = describe(method)
  return (
    <div className="material">
      {methods.length > 1
        ? <RadioEntries label={t("material.method")} value={method.id} options={methods.map(describe)} onChange={(next) => onChange({ ...entered, method: next })} />
        : about.hint && <p className="hint">{about.hint}</p>}
      {!isKind(method)
        ? flows.length > 1 && <SelectField label={t("login.method")} value={entered.flow || flows[0]!.value} options={flows} onChange={(flow) => onChange({ ...entered, flow })} />
        : method.id === "raw"
          ? <SecretField long required label={t("material.raw")} hint={t("material.rawHint")} value={values.raw ?? ""} onChange={(next) => set({ raw: next })}
              error={checked && !values.raw?.trim() ? t("issue.required") : undefined} />
          : <Parts key={method.id} channel={channel?.id ?? ""} kind={method} values={values} set={set} checked={checked} />}
    </div>
  )
}

function Parts({ channel, kind, values, set, checked }: {
  channel: string
  kind: Kind
  values: Record<string, string>
  set: (values: Record<string, string>) => void
  checked: boolean
}) {
  const { t } = useTranslation()
  const text = useLabel()
  const missing = lacksSecret(kind, values) ? kind.parts.find((part) => part.secret) : undefined
  const field = (part: Part) => {
    const issue = checked ? partIssue(channel, part, values[part.name] ?? "") ?? (part === missing ? "required" : null) : null
    const name = text(`part.${channel}_${part.name}`, text(`part.${part.name}`, spoken(part.name)))
    const props = {
      label: part.required ? name : t("material.optional", { name }),
      hint: text(`partHint.${channel}_${part.name}`, text(`partHint.${part.name}`, "")) || undefined,
      error: issue ? t(`partIssue.${issue}`, { prefix: part.prefix ?? "" }) : undefined,
      placeholder: part.placeholder ?? (part.prefix && `${part.prefix}…`),
      value: values[part.name] ?? "",
      onChange: (value: string) => set({ [part.name]: value }),
    }
    return part.secret ? <SecretField key={part.name} {...props} long={part.long} /> : <TextField key={part.name} code {...props} />
  }
  const extra = kind.parts.filter((part) => part.extra)
  return (
    <>
      {kind.file && <FileReader kind={kind} onRead={set} />}
      {kind.id === "federation" && <FederationHelp values={values} set={set} />}
      {kind.parts.filter((part) => !part.extra).map(field)}
      {extra.length > 0 && <details className="fold"><summary><span>{t("material.extra")}</span> <small>{t("material.extraHint")}</small></summary>
        <div className="material">{extra.map(field)}</div></details>}
    </>
  )
}

/** The file stays in the browser. Only the fields below are sent. */
function FileReader({ kind, onRead }: { kind: Kind; onRead: (values: Record<string, string>) => void }) {
  const { t } = useTranslation()
  const text = useLabel()
  const input = useRef<HTMLInputElement>(null)
  const [state, setState] = useState<{ file: string; found: string[] } | null>(null)
  const read = async (file: File) => {
    const content = await file.text()
    const cookies = kind.file === "cookies"
    const header = cookies ? cookieHeader(content) : ""
    const found = cookies ? (header.includes("=") && !header.startsWith("[") ? { cookie: header } : null) : readFile(content, kind)
    if (found) onRead(found)
    setState({ file: file.name, found: Object.keys(found ?? {}) })
  }
  return (
    <Field label={t(`material.file_${kind.file!}`)} hint={t(`material.fileHint_${kind.file!}`)}
      error={state && !state.found.length ? t("material.fileFailed", { file: state.file }) : undefined}>
      {(field) => (
        <div className="stored">
          <input {...field} ref={input} type="file" hidden accept={kind.file === "cookies" ? ".json,.txt" : ".json"}
            onChange={(event) => {
              const file = event.target.files?.[0]
              event.target.value = ""
              if (file) void read(file)
            }} />
          <Button onClick={() => input.current?.click()}><Upload size={14} aria-hidden />{t("material.choose")}</Button>
          <span role="status">{state?.found.length ? t("material.fileRead", { file: state.file, fields: state.found.map((name) => text(`part.${name}`, spoken(name))).join(", ") }) : ""}</span>
        </div>
      )}
    </Field>
  )
}

function FederationHelp({ values, set }: { values: Record<string, string>; set: (values: Record<string, string>) => void }) {
  const { t } = useTranslation()
  const [jwk, setJwk] = useState("")
  const create = async () => {
    const { jwk: created, ...key } = await createFederationKey()
    setJwk(created)
    set({ ...key, issuer: values.issuer || `https://gpmux.invalid/${key.key_id}` })
  }
  return (
    <ol className="steps">
      <li>
        <p>{t("federation.key")}</p>
        {window.isSecureContext
          ? <div className="actions"><Button onClick={() => void create()}><KeyRound size={14} aria-hidden />{t("federation.create")}</Button></div>
          : <p className="hint">{t("federation.insecure")}</p>}
      </li>
      <li>
        <p>{t("federation.register")}</p>
        {jwk && <div className="stored"><CopyButton value={jwk} label={t("federation.copyKey")} /><CopyButton value={values.issuer ?? ""} label={t("federation.copyIssuer")} /></div>}
        <p className="hint">{t("federation.registerHint")}</p>
      </li>
      <li><p>{t("federation.ids")}</p></li>
    </ol>
  )
}
