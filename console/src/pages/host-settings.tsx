import { useQuery } from "@tanstack/react-query"
import { useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import { useFormat } from "@/lib/format"
import { Button, CopyButton } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { ErrorText, Loaded } from "@/ui/states"
import { toast } from "@/ui/toast"
import { Https } from "./https"

/** Take effect at once, unlike the settings of the configuration. */
export const HostSettings = () => <><Https /><CustomConsole /><MasterKey /></>

function base64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve((reader.result as string).split(",", 2)[1] ?? "")
    reader.onerror = () => reject(reader.error ?? new Error(file.name))
    reader.readAsDataURL(file)
  })
}

function CustomConsole() {
  const { t } = useTranslation()
  const format = useFormat()
  const input = useRef<HTMLInputElement>(null)
  const bundle = useQuery({ queryKey: ["console"], queryFn: ({ signal }) => call("GET /operator/console", { signal }) })
  const install = useAction(async (file: File) => call("PUT /operator/console", { body: { archive: await base64(file) } }), ["console"])
  const remove = useAction(() => call("DELETE /operator/console"), ["console"])
  const recovery = `${window.location.origin}/console/?console=builtin`
  return (
    <Section title={t("host.console")} tools={<>
      {bundle.data && <Button busy={remove.isPending} onClick={() => remove.mutate(undefined, { onSuccess: () => toast(t("host.removed")) })}>{t("host.remove")}</Button>}
      <input ref={input} type="file" hidden accept=".zip,application/zip" aria-label={t("host.upload")} onChange={(event) => {
        const file = event.target.files?.[0]
        event.target.value = ""
        if (file) install.mutate(file, { onSuccess: () => toast(t("host.uploaded")) })
      }} />
      <Button busy={install.isPending} onClick={() => input.current?.click()}>{t("host.upload")}</Button>
    </>}>
      <Loaded result={bundle} permission="view_configuration" rows={1}>
        {(data) => data ? <div className="stack">
          <p>{t("host.installed", { time: format.dateTime(data.installed_at_ms), files: format.number(data.files), size: format.bytes(data.bytes) })}</p>
          <p className="hint">{t("host.recover")} <code>{recovery}</code> <CopyButton value={recovery} /></p>
        </div> : <p className="hint">{t("host.builtin")}</p>}
      </Loaded>
      <ErrorText error={install.error ?? remove.error} />
    </Section>
  )
}

function MasterKey() {
  const { t } = useTranslation()
  const [asking, setAsking] = useState(false)
  const state = useQuery({ queryKey: ["maintenance"], queryFn: ({ signal }) => call("GET /operator/maintenance", { signal }) })
  if (!state.data?.master_key) return null
  const { master_key, restart } = state.data
  const file = master_key === "file"
  return (
    <Section title={t("host.key")} tools={file && <Button onClick={() => setAsking(true)}>{t("host.rotate")}</Button>}>
      <p className="hint">{t(file ? "host.keyBody" : "host.env")}</p>
      {asking && <Confirm title={t("host.rotateTitle")} action={t("host.rotate")} onClose={() => setAsking(false)}
        run={async () => {
          await call("POST /operator/maintenance/master-key")
          toast(t(restart ? "maintenance.restarting" : "host.rotated"))
        }}>
        <p>{t(restart ? "host.rotateRestart" : "host.rotateLater")}</p>
        <p>{t("host.several")}</p>
      </Confirm>}
    </Section>
  )
}
