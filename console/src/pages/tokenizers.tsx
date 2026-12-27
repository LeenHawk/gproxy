import { Link2, Star, StarOff, Trash2 } from "lucide-react"
import { useQuery } from "@tanstack/react-query"
import { useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import type { ConfigDocument, TokenizerConfig, Vocabulary, VocabularySource } from "@/api/types"
import { Meter } from "@/charts/meter"
import { equal } from "@/lib/document"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { Actions, Button, SelectField, TextField, Toggle } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table } from "@/ui/table"
import { toast } from "@/ui/toast"

const HUB = "https://huggingface.co"
const MAX_BYTES = 64 * 1024 * 1024
const KEY = ["tokenizers"]

const full = (source: VocabularySource): VocabularySource =>
  "upload" in source ? source
    : { repo: source.repo, revision: source.revision ?? "main", filename: source.filename ?? "tokenizer.json" }
const same = (a: VocabularySource | null, b: VocabularySource | null) => !!a && !!b && equal(full(a), full(b))

function sourceName(source: VocabularySource): string {
  if ("upload" in source) return source.upload
  const { repo, revision, filename } = full(source) as Exclude<VocabularySource, { upload: string }>
  return [repo, revision !== "main" && `@${revision}`, filename !== "tokenizer.json" && ` ${filename}`].filter(Boolean).join("")
}

/** The upstream names of models, which is what a count looks up. */
function nativeModels(document: ConfigDocument): string[] {
  const names = document.providers.flatMap(({ models, model_routes = {} }) => [
    ...Object.values(models), ...Object.values(model_routes).flatMap(({ alternatives = [] }) => alternatives.map(({ model }) => model)),
  ])
  return [...new Set(names)].sort()
}

type Asking = { kind: "download" | "upload" | "token" } | { kind: "bind"; source: VocabularySource | null } | { kind: "remove"; row: Vocabulary }

export function TokenizerSettings({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const format = useFormat()
  const { readOnly } = useDraft()
  const [asking, setAsking] = useState<Asking | null>(null)
  const library = useQuery({
    queryKey: KEY,
    queryFn: ({ signal }) => call("GET /operator/tokenizers", { signal }),
    refetchInterval: ({ state: { data } }) => data?.downloads.some(({ error }) => error === null) ? 1000 : false,
  })
  const { tokenizers } = document
  const set = (next: Partial<TokenizerConfig>) => edit((current) => ({ ...current, tokenizers: { ...current.tokenizers, ...next } }))
  const bindings = Object.entries(tokenizers.models)
  const users = (source: VocabularySource | null) => bindings.filter(([, other]) => same(other, source)).map(([model]) => model)
  const unbind = (model: string) => edit((current) => {
    const { [model]: _, ...models } = current.tokenizers.models
    return { ...current, tokenizers: { ...current.tokenizers, models } }
  })
  const close = () => setAsking(null)
  return (
    <>
      <Loaded result={library} permission="view_configuration" rows={5}>
        {({ stored, downloads, token_endpoint: token }) => {
          const sources = stored.flatMap(({ source }) => source ? [source] : [])
          const choices = [...sources, ...(tokenizers.default ? [tokenizers.default] : []), ...bindings.map(([, source]) => source)]
            .filter((source, index, all) => all.findIndex((other) => same(other, source)) === index)
          const chosen = choices.findIndex((source) => same(source, tokenizers.default))
          return (
            <>
              <Section title={t("tokenizers.files")} note={t("tokenizers.filesNote")} tools={!readOnly && <>
                <Button onClick={() => setAsking({ kind: "upload" })}>{t("tokenizers.upload")}</Button>
                <Button onClick={() => setAsking({ kind: "download" })}>{t("tokenizers.download")}</Button>
              </>}>
                {downloads.length > 0 && (
                  <ul className="transfers">
                    {downloads.map((item) => {
                      const name = sourceName(item)
                      return (
                        <li key={name}>
                          <span>{name}</span>
                          {item.error !== null
                            ? <Status tone="fault">{t("tokenizers.failed", { reason: item.error })}</Status>
                            : <>
                              <span role="status">{t("tokenizers.downloading")} {format.bytes(item.received)}{item.total ? ` / ${format.bytes(item.total)}` : ""}</span>
                              {item.total ? <Meter share={item.received / item.total} label={name} /> : null}
                            </>}
                        </li>
                      )
                    })}
                  </ul>
                )}
                {stored.length ? (
                  <Table label={t("tokenizers.files")} rows={stored} rowKey={(row) => `${row.kind}/${row.id}`} columns={[
                    {
                      id: "name", label: t("tokenizers.name"), primary: true, sort: (row) => row.source ? sourceName(row.source) : row.id,
                      cell: (row) => <>{row.source ? sourceName(row.source) : <code>{row.id.slice(0, 12)}</code>}{!row.current && <> <Status tone="idle">{t("tokenizers.otherEndpoint")}</Status></>}</>,
                    },
                    { id: "kind", label: t("tokenizers.origin"), cell: (row) => t(`tokenizers.kind_${row.kind}`) },
                    {
                      id: "models", label: t("tokenizers.usedBy"),
                      cell: (row) => [...(same(row.source, tokenizers.default) ? [t("tokenizers.default")] : []), ...users(row.source)].join(", ") || "–",
                    },
                    { id: "size", label: t("tokenizers.size"), numeric: true, sort: (row) => row.bytes, cell: (row) => format.bytes(row.bytes) },
                    { id: "stored", label: t("tokenizers.stored"), sort: (row) => row.stored_at_ms, cell: (row) => format.minute(row.stored_at_ms) },
                    {
                      id: "actions", label: t("tokenizers.actions"), aside: true,
                      cell: (row) => readOnly ? null : <Actions label={t("tokenizers.actions")} items={[
                        ...(row.source && row.current ? [
                          { icon: Link2, label: t("tokenizers.bind"), onSelect: () => setAsking({ kind: "bind", source: row.source }) },
                          same(row.source, tokenizers.default)
                            ? { icon: StarOff, label: t("tokenizers.unsetDefault"), onSelect: () => set({ default: null }) }
                            : { icon: Star, label: t("tokenizers.setDefault"), onSelect: () => set({ default: row.source }) },
                        ] : []),
                        { icon: Trash2, label: t("tokenizers.delete"), danger: true, onSelect: () => setAsking({ kind: "remove", row }) },
                      ]} />,
                    },
                  ]} />
                ) : <Empty title={t("tokenizers.empty")}>{t("tokenizers.emptyBody")}</Empty>}
              </Section>
              <Section title={t("tokenizers.bindings")} note={t("tokenizers.bindingsNote")}
                tools={!readOnly && choices.length > 0 && <Button onClick={() => setAsking({ kind: "bind", source: null })}>{t("tokenizers.bind")}</Button>}>
                <div className="form-grid">
                  <SelectField label={t("tokenizers.default")} value={String(chosen)}
                    options={[{ value: "-1", label: t("tokenizers.builtin") }, ...choices.map((source, index) => ({ value: String(index), label: sourceName(source) }))]}
                    onChange={(value) => set({ default: choices[Number(value)] ?? null })} />
                </div>
                {bindings.length > 0 && (
                  <Table label={t("tokenizers.bindings")} rows={bindings} rowKey={([model]) => model} columns={[
                    { id: "model", label: t("tokenizers.model"), primary: true, sort: ([model]) => model, cell: ([model]) => <code>{model}</code> },
                    { id: "source", label: t("tokenizers.vocabulary"), cell: ([, source]) => sourceName(source) },
                    {
                      id: "actions", label: t("tokenizers.actions"), aside: true,
                      cell: ([model]) => readOnly ? null : <Button variant="quiet" onClick={() => unbind(model)}>{t("tokenizers.unbind")}</Button>,
                    },
                  ]} />
                )}
              </Section>
              <Section title={t("tokenizers.source")}>
                <Toggle label={t("tokenizers.auto")} checked={tokenizers.auto_download}
                  onChange={(auto_download) => set({ auto_download })} />
                <div className="form-grid">
                  <TextField code type="url" label={t("tokenizers.endpoint")} hint={t("tokenizers.endpointHint")} placeholder={HUB}
                    value={tokenizers.endpoint ?? ""} onChange={(value) => set({ endpoint: value || null })} />
                </div>
                <p>{token ? t("tokenizers.tokenFor", { endpoint: token }) : t("tokenizers.noToken")}{" "}
                  {!readOnly && <Button variant="quiet" onClick={() => setAsking({ kind: "token" })}>{t(token ? "tokenizers.changeToken" : "tokenizers.addToken")}</Button>}</p>
              </Section>
              {asking?.kind === "bind" && <BindDialog document={document} choices={choices} source={asking.source} onClose={close}
                onBind={(model, source) => edit((current) => ({
                  ...current, tokenizers: { ...current.tokenizers, models: { ...current.tokenizers.models, [model]: source } },
                }))} />}
              {asking?.kind === "token" && <TokenDialog stored={token !== null} onClose={close} />}
            </>
          )
        }}
      </Loaded>
      {asking?.kind === "download" && <DownloadDialog onClose={close} />}
      {asking?.kind === "upload" && <UploadDialog onClose={close} />}
      {asking?.kind === "remove" && <RemoveDialog row={asking.row} onClose={close} />}
    </>
  )
}

function DownloadDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const [repo, setRepo] = useState("")
  const [revision, setRevision] = useState("")
  const [filename, setFilename] = useState("")
  const download = useAction(() => call("POST /operator/tokenizers/download", {
    body: { repo: repo.trim(), revision: revision.trim() || null, filename: filename.trim() || null },
  }), KEY)
  const { busy, error, submit } = useSubmit(() => download.mutateAsync(), onClose)
  return (
    <Dialog title={t("tokenizers.download")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("tokenizers.download")}</Button>
    </>}>
      <TextField code required label={t("tokenizers.repo")} placeholder="Qwen/Qwen3-8B" value={repo} onChange={setRepo} />
      <TextField code label={t("tokenizers.revision")} placeholder="main" value={revision} onChange={setRevision} />
      <TextField code label={t("tokenizers.filename")} placeholder="tokenizer.json" value={filename} onChange={setFilename} />
      <p className="hint">{t("tokenizers.downloadHint")}</p>
      <ErrorText error={error} />
    </Dialog>
  )
}

function UploadDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const [file, setFile] = useState<File | null>(null)
  const [name, setName] = useState("")
  const upload = useAction(async () => {
    if (file) await call("POST /operator/tokenizers/upload", { body: { name: name.trim(), content: await file.text() } })
  }, KEY)
  const { busy, error, submit } = useSubmit(() => upload.mutateAsync(), () => {
    toast(t("tokenizers.uploaded"))
    onClose()
  })
  const large = file !== null && file.size > MAX_BYTES
  return (
    <Dialog title={t("tokenizers.upload")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy} disabled={!file || large}>{t("tokenizers.upload")}</Button>
    </>}>
      <label className="field">
        <span>{t("tokenizers.file")}</span>
        <input type="file" required accept=".json,application/json" onChange={(event) => {
          const next = event.target.files?.[0] ?? null
          setFile(next)
          if (next && !name) setName(next.name.replace(/\.json$/i, "").replace(/[^\w.-]/g, "-").replace(/^\.+/, "").slice(0, 100))
        }} />
      </label>
      {large && <p className="error-text"><Status tone="fault">{t("tokenizers.tooLarge")}</Status></p>}
      <TextField code required maxLength={100} pattern="[A-Za-z0-9_\-][A-Za-z0-9_.\-]*" label={t("tokenizers.name")} hint={t("tokenizers.nameHint")} value={name} onChange={setName} />
      <ErrorText error={error} />
    </Dialog>
  )
}

function RemoveDialog({ row, onClose }: { row: Vocabulary; onClose: () => void }) {
  const { t } = useTranslation()
  const remove = useAction(() => call("DELETE /operator/tokenizers/files/{kind}/{id}", { path: { kind: row.kind, id: row.id } }), KEY)
  return (
    <Confirm danger title={t("tokenizers.deleteTitle", { name: row.source ? sourceName(row.source) : row.id })} action={t("tokenizers.delete")}
      run={() => remove.mutateAsync()} onClose={onClose}>
      <p>{t("tokenizers.deleteBody")}</p>
    </Confirm>
  )
}

function BindDialog({ document, choices, source, onBind, onClose }: {
  document: ConfigDocument
  choices: VocabularySource[]
  source: VocabularySource | null
  onBind: (model: string, source: VocabularySource) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const [model, setModel] = useState("")
  const [index, setIndex] = useState(() => String(Math.max(0, choices.findIndex((other) => same(other, source)))))
  const models = useMemo(() => nativeModels(document), [document])
  const { busy, error, submit } = useSubmit(() => onBind(model.trim(), choices[Number(index)]), onClose)
  return (
    <Dialog title={t("tokenizers.bind")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy} disabled={!model.trim()}>{t("tokenizers.bind")}</Button>
    </>}>
      <TextField code required label={t("tokenizers.model")} suggestions={models} value={model} onChange={setModel} />
      <SelectField label={t("tokenizers.vocabulary")} value={index} onChange={setIndex}
        options={choices.map((choice, at) => ({ value: String(at), label: sourceName(choice) }))} />
      <ErrorText error={error} />
    </Dialog>
  )
}

function TokenDialog({ stored, onClose }: { stored: boolean; onClose: () => void }) {
  const { t } = useTranslation()
  const [token, setToken] = useState("")
  const save = useAction(() => call("PUT /operator/tokenizers/token", { body: { token: token.trim() } }), KEY)
  const remove = useAction(() => call("DELETE /operator/tokenizers/token"), KEY)
  const saving = useSubmit(() => save.mutateAsync(), onClose)
  const removing = useSubmit(() => remove.mutateAsync(), onClose)
  return (
    <Dialog title={t("tokenizers.token")} onClose={onClose} onSubmit={saving.submit} footer={<>
      {stored && <Button variant="danger" busy={removing.busy} onClick={removing.submit}>{t("tokenizers.removeToken")}</Button>}
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={saving.busy}>{t("action.save")}</Button>
    </>}>
      <TextField required type="password" autoComplete="off" label={t("tokenizers.token")} hint={t("tokenizers.tokenHint")} value={token} onChange={setToken} />
      <ErrorText error={saving.error ?? removing.error} />
    </Dialog>
  )
}
