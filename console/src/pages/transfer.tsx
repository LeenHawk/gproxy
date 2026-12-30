import { useQueryClient } from "@tanstack/react-query"
import { Upload } from "lucide-react"
import { useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import type { ConfigDocument, ImportChanges, ImportConfiguration, ImportPreview } from "@/api/generated"
import { diff } from "@/lib/document"
import { ChangeList } from "@/ui/changes"
import { Button, Field, Toggle } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { RadioEntries } from "@/ui/entries"
import { Facts, Section } from "@/ui/page"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

declare global {
  interface Window {
    /** Added by the Android application, whose WebView ignores downloads. */
    GproxyFiles?: { save(name: string, type: string, text: string): void }
  }
}

function save(name: string, text: string) {
  if (window.GproxyFiles) return window.GproxyFiles.save(name, "application/json", text)
  const link = document.createElement("a")
  link.href = URL.createObjectURL(new Blob([text], { type: "application/json" }))
  link.download = name
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 60_000)
}

export function TransferSettings() {
  return <><Export /><Import /></>
}

function Export() {
  const { t } = useTranslation()
  const [secrets, setSecrets] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const run = async () => {
    setBusy(true)
    setError(null)
    try {
      const text = await call("POST /operator/export", { body: { secrets } })
      save(`gproxy-configuration-${new Date().toISOString().slice(0, 10)}${secrets ? "-secrets" : ""}.json`, text)
      setSecrets(false)
    } catch (reason) {
      setError(reason)
    }
    setBusy(false)
  }
  return (
    <Section title={t("transfer.export")} note={t("transfer.contents")}>
      <div className="stack">
        <Toggle label={t("transfer.secrets")} hint={secrets ? undefined : t("transfer.secretsHint")} checked={secrets} onChange={setSecrets} />
        {secrets && <p><Status tone="caution">{t("transfer.secretsWarning")}</Status></p>}
        <ErrorText error={error} />
        <div><Button variant={secrets ? "danger" : "primary"} busy={busy} onClick={() => void run()}>
          {t(secrets ? "transfer.runSecrets" : "transfer.run")}
        </Button></div>
      </div>
    </Section>
  )
}

interface Checked {
  input: ImportConfiguration
  before: ConfigDocument
  preview: ImportPreview
}

function Import() {
  const { t } = useTranslation()
  const client = useQueryClient()
  const picker = useRef<HTMLInputElement>(null)
  const [file, setFile] = useState<{ name: string; text: string } | null>(null)
  const [replace, setReplace] = useState(false)
  const [checked, setChecked] = useState<Checked | null>(null)
  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)

  const check = async (text: string, replace: boolean) => {
    const input = { file: text, replace }
    setChecked(null)
    setError(null)
    setBusy(true)
    try {
      const preview = await call("POST /operator/import/preview", { body: input })
      const current = await call("GET /config")
      if (current.revision !== preview.revision) throw new ApiError("conflict", 409, t("transfer.moved"))
      setChecked({ input, before: current.value, preview })
    } catch (reason) {
      setError(reason)
    }
    setBusy(false)
  }
  const apply = async ({ input, preview }: Checked) => {
    const result = await call("POST /operator/import", { body: { expected_revision: preview.revision, value: input } })
    setFile(null)
    setChecked(null)
    await client.invalidateQueries()
    if (result.credentials_failed.length) {
      toast(t("transfer.failed", { names: result.credentials_failed.join(", ") }), "fault")
    } else toast(t("transfer.done", { revision: result.revision }))
  }

  return (
    <Section title={t("transfer.import")}>
      <div className="stack">
        <Field label={t("transfer.file")}>
          {(field) => (
            <div className="stored">
              <input {...field} ref={picker} type="file" hidden accept=".json,application/json" onChange={(event) => {
                const chosen = event.target.files?.[0]
                event.target.value = ""
                if (!chosen) return
                void chosen.text().then((text) => {
                  setFile({ name: chosen.name, text })
                  return check(text, replace)
                }, setError)
              }} />
              <Button disabled={busy} onClick={() => picker.current?.click()}><Upload size={14} aria-hidden />{t("transfer.choose")}</Button>
              <span role="status">{file?.name}</span>
            </div>
          )}
        </Field>
        <fieldset className="plain" disabled={busy}>
          <RadioEntries label={t("transfer.mode")} value={replace ? "replace" : "merge"}
            options={(["merge", "replace"] as const).map((value) => ({ value, label: t(`transfer.${value}`), hint: t(`transfer.${value}Hint`) }))}
            onChange={(value) => {
              setReplace(value === "replace")
              if (file) void check(file.text, value === "replace")
            }} />
        </fieldset>
        {busy && <p role="status" className="hint">{t("transfer.checking")}</p>}
        <ErrorText error={error} />
        {checked && <Outcome checked={checked} onApply={() => setConfirming(true)} />}
      </div>
      {confirming && checked && (
        <Confirm danger={checked.input.replace} title={t(checked.input.replace ? "transfer.replaceTitle" : "transfer.mergeTitle")}
          action={t("transfer.apply")} run={() => apply(checked)} onClose={() => setConfirming(false)}>
          <p>{t(checked.input.replace ? "transfer.replaceBody" : "transfer.mergeBody")}</p>
          {checked.preview.secrets && <p>{t("transfer.shared")}</p>}
        </Confirm>
      )}
    </Section>
  )
}

const LISTS = [
  "credentials_added", "credentials_changed", "credentials_removed", "credentials_missing", "providers_disabled", "incomplete",
] as const satisfies (keyof ImportChanges)[]

function Outcome({ checked: { before, preview }, onApply }: { checked: Checked; onApply: () => void }) {
  const { t } = useTranslation()
  const labels = new Map([before, preview.document].flatMap(({ providers, mcp_servers }) =>
    [...providers, ...mcp_servers].flatMap(({ credentials }) => credentials.map(({ id, label }) => [id, label] as const))))
  const changes = diff(before, preview.document)
  const lists = LISTS.filter((name) => preview.changes[name].length)
  const secrets = preview.changes.credentials_added.length + preview.changes.credentials_changed.length + preview.changes.credentials_removed.length
  if (!changes.length && !secrets) return <p><Status tone="clear">{t("transfer.same")}</Status></p>
  return (
    <>
      {!preview.secrets && <p className="hint">{t("transfer.noSecrets")}</p>}
      {lists.length > 0 && <Facts items={lists.map((name) => [
        t(`transfer.${name}`),
        preview.changes[name].map((id) => name.startsWith("credentials") ? labels.get(id) || id : id).join(", "),
      ])} />}
      <ChangeList changes={changes} />
      <div className="actions"><Button variant="primary" onClick={onApply}>{t("transfer.apply")}</Button></div>
    </>
  )
}
