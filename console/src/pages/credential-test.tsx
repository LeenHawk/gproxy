import { Play } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction, useConfig, useUpstreams } from "@/api/queries"
import { useCredentialNames } from "@/lib/credentials"
import { useFormat } from "@/lib/format"
import { upstreamModels } from "@/lib/model-routes"
import { Button, SelectField, TextField } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"

/** Sends one small request with one of these credentials. For a given model, opening it is the demand. */
export function CredentialTest({ credentials, model: given, onClose }: { credentials: string[]; model?: string; onClose: () => void }) {
  const { t } = useTranslation()
  const format = useFormat()
  const config = useConfig()
  const names = useCredentialNames()
  const upstreams = useUpstreams()
  const [picked, setPicked] = useState<string | null>(null)
  const usable = credentials.find((item) => upstreams.data?.some(({ credential_id, enabled, invalid }) => credential_id === item && enabled && invalid === null))
  const id = picked ?? usable ?? credentials[0]!
  const nameOf = (item: string) => names.get(item) ?? item
  const [typed, setTyped] = useState<string | null>(given ?? null)
  const provider = config.data?.value.providers.find((item) => item.credentials.some((credential) => credential.id === id))
  const models = provider ? [...new Set(upstreamModels(provider))].sort() : []
  const model = typed ?? models[0] ?? ""
  const test = useAction((name: string) => call("POST /operator/credentials/{id}/test", { path: { id }, body: { model: name } }), ["upstreams"])
  const result = test.data
  const started = useRef(false)
  const ready = given !== undefined && !upstreams.isPending
  const { mutate } = test
  useEffect(() => {
    if (!ready || started.current) return
    started.current = true
    mutate(given)
  }, [ready, given, mutate])
  return (
    <Dialog title={t("credentialTest.title", { id: given ?? nameOf(id) })} onClose={onClose} onSubmit={() => { if (model.trim() && !test.isPending) test.mutate(model.trim()) }} footer={<>
      <Button onClick={onClose}>{t("action.close")}</Button>
      <Button type="submit" variant="primary" busy={test.isPending} disabled={!model.trim()}><Play size={14} aria-hidden data-icon="inline-start" />{t("credentialTest.run")}</Button>
    </>}>
      <p>{t("credentialTest.note")}</p>
      {credentials.length > 1 && <SelectField label={t("credentialTest.credential")} value={id} disabled={test.isPending}
        options={credentials.map((item) => ({ value: item, label: nameOf(item) }))} onChange={(next) => {
          setPicked(next)
          test.reset()
        }} />}
      <TextField code required label={t("credentialTest.model")} suggestions={models} value={model} disabled={test.isPending} onChange={(next) => {
        setTyped(next)
        test.reset()
      }} />
      <ErrorText error={test.error} />
      {result && <section role="status" className="mt-4 grid gap-2 border-t border-border pt-4">
        <p className="flex flex-wrap items-center gap-x-4">
          <Status tone={result.ok ? "clear" : "fault"}>{t(result.ok ? "credentialTest.ok" : "credentialTest.failed")}</Status>
          <span className="text-muted-foreground tabular-nums">{format.number(result.latency_ms)} ms{result.status !== null && ` · HTTP ${result.status}`}</span>
        </p>
        {result.error && <p className="break-words whitespace-pre-wrap">{result.error}</p>}
        {result.ok && <p className="max-h-64 overflow-auto break-words whitespace-pre-wrap">{result.reply || t("credentialTest.empty")}</p>}
      </section>}
    </Dialog>
  )
}
