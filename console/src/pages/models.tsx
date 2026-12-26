import { useQueries, useQuery } from "@tanstack/react-query"
import { Info, Plus, RotateCw } from "lucide-react"
import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import { useUpstreams } from "@/api/queries"
import type { ConfigDocument, Provider, Upstream, VendorModel } from "@/api/types"
import { editProvider, useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { membersOf } from "@/lib/model-routes"
import { to, useParams } from "@/lib/router"
import { followModels } from "@/policies/variants"
import { Button, IconButton, Link, Segments, TextField } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Page } from "@/ui/page"
import { SearchBox } from "@/ui/provider-parts"
import { SearchableSelect } from "@/ui/searchable-select"
import { Empty, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { ModelActions, ModelNote } from "./model-actions"
import { ModelFactsDialog } from "./model-facts"
import { setupPath } from "./setup"

const PriceCatalog = lazy(() => import("@/policies/price-catalog-dialog").then((module) => ({ default: module.PriceCatalog })))

type View = "public" | "upstream"

/** What clients can ask for, and what the vendors offer. */
export function ModelsPage() {
  const { t } = useTranslation()
  const { config, document, base, edit, readOnly } = useDraft()
  const [pricing, setPricing] = useState(false)
  const [params, update] = useParams()
  const view: View = params.get("view") === "upstream" ? "upstream" : "public"
  const chosen = document?.providers.find(({ id }) => id === params.get("provider"))
  const [search, setSearch] = useState("")
  const words = search.toLowerCase().trim()
  const providers = chosen ? [chosen] : document?.providers ?? []
  return (
    <Page title={t("nav.models")} tools={!!document?.providers.length && <Button disabled={readOnly} onClick={() => setPricing(true)}>{t("priceCatalog.open")}</Button>}>
      {document
        ? !document.providers.length
          ? <Empty title={t("providers.empty")} action={<Link to={setupPath()}>{t("providers.add")}</Link>} />
          : <>
              <div className="mb-4 flex flex-wrap items-center gap-3">
                <Segments label={t("nav.models")} value={view} onChange={(next) => update({ view: next === "public" ? null : next })}
                  options={[{ value: "public", label: t("models.public") }, { value: "upstream", label: t("models.upstream") }]} />
                <SearchBox className="w-full max-w-xs" label={t("provider.searchModels")} value={search} onChange={setSearch} />
                <div className="w-full max-w-60">
                  <SearchableSelect id="model-provider" label={t("filter.provider")} value={chosen?.id ?? ""} onChange={(id) => update({ provider: id || null })}
                    options={[{ value: "", label: t("models.allProviders") }, ...document.providers.map(({ id, name }) => ({ value: id, label: name || id }))]} />
                </div>
              </div>
              {view === "public"
                ? <PublicModels providers={providers} published={base?.value} words={words} />
                : <UpstreamModels providers={providers} words={words} />}
            </>
        : <Loaded result={config} permission="view_configuration" rows={6}>{() => null}</Loaded>}
      {pricing && document && <Suspense fallback={null}><PriceCatalog document={document} providers={providers} edit={edit} onClose={() => setPricing(false)} /></Suspense>}
    </Page>
  )
}

const ProviderLink = ({ provider: { id, name } }: { provider: Provider }) => <Link to={to("providers", id)}>{name || id}</Link>

/** The gateway reports no state for credentials of an unpublished provider. */
const usableCredential = ({ credentials }: Provider, upstreams: Upstream[] = []) => credentials.find(({ id }) => {
  const upstream = upstreams.find((item) => item.credential_id === id)
  return !upstream || (upstream.enabled && upstream.invalid === null)
})

interface PublicModel {
  name: string
  sources: { provider: Provider; natives: string[] }[]
}

function PublicModels({ providers, published, words }: { providers: Provider[]; published?: ConfigDocument; words: string }) {
  const { t } = useTranslation()
  const upstreams = useUpstreams()
  const { document, edit, readOnly } = useDraft()
  const [editing, setEditing] = useState<{ provider: Provider; name: string } | null>(null)
  const live = new Set(published?.providers.flatMap(({ models }) => Object.keys(models)))
  const rows = new Map<string, PublicModel>()
  for (const provider of providers) {
    for (const [name, native] of Object.entries(provider.models)) {
      const row = rows.get(name) ?? { name, sources: [] }
      row.sources.push({ provider, natives: membersOf(native, provider.model_routes?.[name]).map(({ model }) => model) })
      rows.set(name, row)
    }
  }
  const found = [...rows.values()].sort((a, b) => a.name.localeCompare(b.name)).filter(({ name, sources }) =>
    [name, ...sources.flatMap(({ provider, natives }) => [provider.id, provider.name, ...natives])].join("\n").toLowerCase().includes(words))
  const state = ({ name, sources }: PublicModel) => {
    if (!live.has(name)) return <Status tone="idle">{t("models.unpublished")}</Status>
    const enabled = sources.filter(({ provider }) => provider.enabled)
    if (!enabled.length) return <Status tone="caution">{t("models.providerOff")}</Status>
    if (!enabled.some(({ provider }) => usableCredential(provider, upstreams.data))) return <Status tone="fault">{t("models.noCredential")}</Status>
    return <Status tone="clear">{t("models.ready")}</Status>
  }
  const columns: Column<PublicModel>[] = [
    { id: "name", label: t("routes.model"), primary: true, sort: ({ name }) => name, cell: ({ name }) => <code>{name}</code> },
    {
      id: "sources", label: `${t("routes.provider")} → ${t("routes.native")}`,
      cell: ({ name, sources }) => <ul>{sources.map(({ provider, natives }) => (
        <li key={provider.id} className="flex flex-wrap items-center gap-x-3">
          <span className="min-w-0 flex-1">
            <span className="block"><ProviderLink provider={provider} /> → <code>{natives.join(", ")}</code></span>
            {document && <ModelNote document={document} provider={provider} name={name} native={natives[0]!} />}
          </span>
          {document && <ModelActions document={document} provider={provider} name={name} native={natives[0]!} readOnly={readOnly}
            onEdit={() => setEditing({ provider, name })} onRemove={() => edit((current) => withoutModel(current, provider.id, name))} />}
        </li>
      ))}</ul>,
    },
    { id: "state", label: t("providers.state"), aside: true, cell: state },
  ]
  if (!rows.size) return <Empty title={t("models.none")}><p>{t("models.noneBody")}</p></Empty>
  if (!found.length) return <p role="status" className="py-4 text-muted-foreground">{t("provider.noMatch")}</p>
  const table = (label: string, models: PublicModel[]) => <Table label={label} columns={columns} rows={models} rowKey={({ name }) => name} scope={words} />
  const dialog = editing && <ModelNames {...editing} edit={edit} onClose={() => setEditing(null)} />
  if (providers.length === 1) return <>{table(t("models.public"), found)}{dialog}</>
  return <>{providers.map((provider) => {
    const own = found.filter(({ sources }) => sources.some((source) => source.provider.id === provider.id))
    const name = provider.name || provider.id
    return own.length > 0 && (
      <details key={provider.id} className="fold" open={words ? true : undefined}>
        <summary>{name} <small>{t("models.count", { count: own.length })}</small></summary>
        {table(name, own)}
      </details>
    )
  })}{dialog}</>
}

function changeModels(document: ConfigDocument, id: string, change: (entries: [string, string][]) => [string, string][], renamed: Record<string, string> = {}): ConfigDocument {
  const before = document.providers.find((provider) => provider.id === id)
  if (!before) return document
  const models = Object.fromEntries(change(Object.entries(before.models)))
  const routes = Object.fromEntries(Object.entries(before.model_routes ?? {}).map(([name, route]) => [renamed[name] ?? name, route]).filter(([name]) => Object.hasOwn(models, name as string)))
  const next = followModels(document, before, models)
  return { ...next, providers: next.providers.map((provider) => {
    if (provider.id !== id) return provider
    const { model_routes: _, ...others } = provider
    return { ...others, models, ...(Object.keys(routes).length && { model_routes: routes }) }
  }) }
}

const withoutModel = (document: ConfigDocument, provider: string, name: string) =>
  changeModels(document, provider, (entries) => entries.filter(([key]) => key !== name))

/** The names of a model for clients and for the vendor. */
function ModelNames({ provider, name, edit, onClose }: { provider: Provider; name: string; edit: Edit; onClose: () => void }) {
  const { t } = useTranslation()
  const [publicName, setPublicName] = useState(name)
  const [native, setNative] = useState(provider.models[name] ?? "")
  const id = publicName.trim()
  const taken = id !== name && Object.hasOwn(provider.models, id)
  return (
    <Dialog title={t("provider.editModel", { name })} onClose={onClose} onSubmit={() => {
      if (!id || taken) return
      // First the name, which its settings follow, and then where it leads.
      edit((current) => changeModels(current, provider.id, (entries) => entries.map(([key, value]) => [key === name ? id : key, value]), { [name]: id }))
      edit((current) => changeModels(current, provider.id, (entries) => entries.map(([key, value]) => [key, key === id ? native.trim() || id : value])))
      onClose()
    }} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary">{t("action.save")}</Button>
    </>}>
      <div className="grid gap-4">
        <TextField code required label={t("routes.model")} value={publicName} error={taken ? t("provider.duplicateModel") : undefined} onChange={setPublicName} />
        <TextField code label={t("routes.native")} value={native} placeholder={id} onChange={setNative} />
      </div>
    </Dialog>
  )
}

/** A vendor that keeps sending cursors must not keep the page busy. */
const PAGES = 20

async function vendorModels(name: string, id: string, signal: AbortSignal) {
  const models = new Map<string, VendorModel>()
  let cursor: string | null = null
  for (let page = 0; page < PAGES; page++) {
    const reply: { models: VendorModel[]; next_cursor: string | null } =
      await call("GET /operator/profiles/{name}/credentials/{id}/models", { path: { name, id }, query: { cursor }, signal })
    for (const model of reply.models) models.set(model.id, model)
    cursor = reply.next_cursor
    if (!cursor) break
  }
  return { models: [...models.values()], complete: !cursor }
}

interface UpstreamModel {
  provider: Provider
  id: string
  label: string | null
  /** Public names that lead here. */
  names: string[]
  /** False if only the configuration knows this model. */
  listed: boolean
}

function UpstreamModels({ providers, words }: { providers: Provider[]; words: string }) {
  const { t } = useTranslation()
  const { edit, readOnly } = useDraft()
  const upstreams = useUpstreams()
  const format = useFormat()
  const [shown, setShown] = useState<{ provider: string; model: string }>()
  const settled = !upstreams.isPending
  const asked = providers.map((provider) => (
    { provider, credential: provider.profile ? usableCredential(provider, upstreams.data)?.id : undefined }
  ))
  const lists = useQueries({
    queries: asked.map(({ provider, credential }) => ({
      queryKey: ["vendor-catalog", provider.profile, credential],
      queryFn: ({ signal }: { signal: AbortSignal }) => vendorModels(provider.profile!, credential!, signal),
      enabled: settled && credential !== undefined,
      staleTime: Infinity,
      refetchOnReconnect: false,
      retry: false,
    })),
  })
  // Reading a vendor list also stores what it says about the models.
  const loaded = lists.filter(({ isSuccess }) => isSuccess).length
  const summaries = useQuery({
    queryKey: ["models", loaded],
    queryFn: ({ signal }) => call("GET /operator/models", { signal }),
    placeholderData: (previous) => previous,
  })
  const facts = new Map(summaries.data?.map((item) => [JSON.stringify([item.provider, item.model]), item]))
  const factsOf = ({ provider, id }: UpstreamModel) => facts.get(JSON.stringify([provider.id, id]))
  const rows = asked.flatMap(({ provider }, index): UpstreamModel[] => {
    const names = new Map<string, string[]>()
    for (const [name, native] of Object.entries(provider.models)) {
      for (const { model } of membersOf(native, provider.model_routes?.[name])) names.set(model, [...(names.get(model) ?? []), name])
    }
    const list = lists[index]?.data
    const listed = new Set(list?.models.map(({ id }) => id))
    return [
      ...(list?.models ?? []).map(({ id, label }) => ({ provider, id, label, names: names.get(id) ?? [], listed: true })),
      // An incomplete or failed list says nothing about what is missing from it.
      ...[...names].filter(([id]) => !listed.has(id)).map(([id, own]) => ({ provider, id, label: null, names: own, listed: !list?.complete })),
    ]
  })
  const found = rows.filter(({ provider, id, label, names }) =>
    [id, label ?? "", facts.get(JSON.stringify([provider.id, id]))?.display_name ?? "", provider.id, provider.name, ...names].join("\n").toLowerCase().includes(words))
  /** Adding must not redirect a public name that is in use. */
  const free = ({ provider, id, names }: UpstreamModel) => !names.length && !Object.hasOwn(provider.models, id)
  const add = (models: UpstreamModel[]) => {
    for (const { provider } of asked) {
      const own = models.filter((model) => model.provider.id === provider.id)
      if (own.length) editProvider(edit, provider.id, (current) =>
        ({ ...current, models: { ...Object.fromEntries(own.map(({ id }) => [id, id])), ...current.models } }))
    }
  }
  const missing = found.filter(free)
  const loading = !settled || lists.some((list) => list.isFetching)
  const columns: Column<UpstreamModel>[] = [
    {
      id: "id", label: t("routes.native"), primary: true, sort: ({ id }) => id,
      cell: (row) => {
        const label = factsOf(row)?.display_name ?? row.label
        return <><code>{row.id}</code>{label && label !== row.id && <small className="block font-normal text-muted-foreground">{label}</small>}</>
      },
    },
    { id: "provider", label: t("routes.provider"), sort: ({ provider }) => provider.name || provider.id, cell: ({ provider }) => <ProviderLink provider={provider} /> },
    {
      id: "names", label: t("routes.model"), sort: ({ names }) => names[0] ?? null,
      cell: (row) => <div className="flex flex-wrap items-center gap-x-3">
        {row.names.length > 0 && <code>{row.names.join(", ")}</code>}
        {!row.listed && <Status tone="caution">{t("models.unlisted")}</Status>}
        {!row.names.length && (free(row)
          ? <Button variant="quiet" className="-ml-2.5" disabled={readOnly} aria-label={t("models.addOne", { name: row.id })} onClick={() => add([row])}>
              <Plus aria-hidden data-icon="inline-start" />{t("provider.addModel")}
            </Button>
          : <span className="text-muted-foreground">{t("models.taken")}</span>)}
      </div>,
    },
    { id: "context", label: t("models.context"), numeric: true, sort: (row) => factsOf(row)?.context_window ?? null, cell: (row) => format.compact(factsOf(row)?.context_window) },
    { id: "output", label: t("models.output"), numeric: true, sort: (row) => factsOf(row)?.max_output_tokens ?? null, cell: (row) => format.compact(factsOf(row)?.max_output_tokens) },
    {
      id: "facts", label: t("models.metadata"), numeric: true, aside: true,
      cell: ({ provider, id }) => <IconButton icon={Info} label={t("models.metadataOf", { name: id })} onClick={() => setShown({ provider: provider.id, model: id })} />,
    },
  ]
  return (
    <>
      {shown && <ModelFactsDialog {...shown} onClose={() => setShown(undefined)} />}
      <div className="mb-3 flex flex-wrap items-center justify-end gap-2">
        <Button disabled={readOnly || !missing.length} onClick={() => add(missing)}>
          <Plus aria-hidden data-icon="inline-start" />{t("models.addShown", { count: missing.length })}
        </Button>
        <Button variant="quiet" busy={loading} onClick={() => {
          lists.forEach((list, index) => { if (asked[index]?.credential) void list.refetch() })
        }}><RotateCw aria-hidden data-icon="inline-start" />{t("models.reload")}</Button>
      </div>
      {settled && <ul className="mb-3 grid gap-1">
        {asked.map(({ provider, credential }, index) => {
          const error = lists[index]?.error
          if (credential && !error) return null
          const reason = error instanceof ApiError ? error.reason || t(`error.${error.kind === "invalid" ? "unavailable" : error.kind}`, { reason: "" }) : String(error)
          return (
            <li key={provider.id}>
              <ProviderLink provider={provider} />{" "}
              {error ? <Status tone="fault">{t("models.failed", { reason })}</Status> : <Status tone="caution">{t("models.noCredential")}</Status>}
            </li>
          )
        })}
      </ul>}
      {found.length > 0 && <Table label={t("models.upstream")} columns={columns} rows={found} rowKey={({ provider, id }) => JSON.stringify([provider.id, id])} scope={`${words}\n${providers.map(({ id }) => id).join()}`} busy={loading} />}
      {loading && !found.length && <Loading rows={6} />}
      {!loading && !found.length && <p role="status" className="py-4 text-muted-foreground">{t("provider.noMatch")}</p>}
    </>
  )
}
