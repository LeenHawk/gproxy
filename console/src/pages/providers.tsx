import { Plus } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useProviderList, useUpstreams } from "@/api/queries"
import type { ConfigDocument, Provider, ProviderSummary } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { equal } from "@/lib/document"
import { useDraft } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { to, useParams } from "@/lib/router"
import { useStore } from "@/lib/store"
import { problems } from "@/lib/upstream"
import { ChannelIcon } from "@/ui/channel-icon"
import { Button, Link } from "@/ui/controls"
import { Page, Section } from "@/ui/page"
import { ProviderNavigation, SearchBox } from "@/ui/provider-parts"
import { useProfiles } from "@/lib/profiles"
import { Empty, ErrorState, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { ChannelPicker, SetupPage } from "./setup"

/** Shorter lists are read faster than searched. */
const SEARCHED = 8

export function ProvidersPage() {
  const { t } = useTranslation()
  const { config, document, base, edit, readOnly } = useDraft()
  const [params, update] = useParams()
  const adding = params.get("new")
  // Listing providers is a smaller right than reading the configuration.
  const denied = config.error !== null && !document
  const list = useProviderList(denied)
  const [picking, setPicking] = useState(false)
  if (adding && document && !readOnly) {
    return <SetupPage key={adding} id={adding} document={document} edit={edit} />
  }
  const adder = <Button variant="primary" disabled={readOnly} onClick={() => setPicking(true)}><Plus size={16} aria-hidden data-icon="inline-start" />{t("providers.add")}</Button>
  return (
    <Page title={t("nav.providers")} tools={document && document.providers.length > 0 && adder}>
      <ProviderNavigation selected="providers" />
      {(picking || adding === "") && document && !readOnly && <ChannelPicker onClose={() => {
        setPicking(false)
        if (adding === "") update({ new: null })
      }} />}
      {readOnly && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>}
      {document
        ? document.providers.length
          ? <ProviderTable document={document} published={base?.value} />
          : <Empty title={t("providers.empty")} action={adder} />
        : denied && list.data
          ? <Section title={t("providers.visible")} note={t("providers.visibleNote")}><SummaryTable items={list.data.items} /></Section>
          : denied && list.error ? <ErrorState error={config.error} permission="view_configuration" retry={() => void config.refetch()} />
            : <Loaded result={config} rows={6}>{() => null}</Loaded>}
    </Page>
  )
}

function ProviderTable({ document, published }: { document: ConfigDocument; published?: ConfigDocument }) {
  const { t } = useTranslation()
  const format = useFormat()
  const raw = useStore(advanced)
  const profiles = useProfiles()
  const addresses = new Map(profiles.data?.map(profile => [profile.name, profile.base_url]))
  const channelName = useChannelName()
  const [search, setSearch] = useState("")
  const before = new Map(published?.providers.map((provider) => [provider.id, provider]))
  const { providers } = document
  const words = search.toLowerCase().trim()
  const found = providers.filter((provider) =>
    [provider.id, provider.name, channelName(provider.channel), ...Object.keys(provider.models)].join("\n").toLowerCase().includes(words))
  // Pools and weights only say something once somebody uses them.
  const pools = raw || providers.some((provider) => provider.pool !== "default")
  const weights = raw || providers.some((provider) => provider.weight !== null)
  const columns: Column<Provider>[] = [
    {
      id: "name", label: t("filter.provider"), primary: true, sort: (provider) => provider.name,
      cell: (provider) => (
        <Named channel={provider.channel} note={<>{channelName(provider.channel)}{provider.profile && addresses.get(provider.profile) &&
              <> · <code>{addresses.get(provider.profile)?.replace(/^https?:\/\//, "")}</code></>}{raw && provider.name !== provider.id && <> · <code>{provider.id}</code></>}</>}>
          <Link className="font-medium text-foreground no-underline hover:underline" to={to("providers", provider.id)}>{provider.name || provider.id}</Link>
          {!equal(provider, before.get(provider.id)) && <em className="edited">{t(before.has(provider.id) ? "draft.edited" : "draft.new")}</em>}
        </Named>
      ),
    },
    {
      id: "state", label: t("providers.state"), aside: true, sort: (provider) => Number(provider.enabled),
      cell: (provider) => (provider.enabled ? <Status tone="clear">{t("state.enabled")}</Status> : <Status tone="idle">{t("state.disabled")}</Status>),
    },
    { id: "models", label: t("providers.models"), sort: (provider) => Object.keys(provider.models).length, cell: (provider) => <Names items={Object.keys(provider.models)} /> },
    { id: "credentials", label: t("nav.credentials"), numeric: true, sort: (provider) => provider.credentials.length, cell: (provider) => <Accounts provider={provider} /> },
    ...(pools ? [{ id: "pool", label: t("providers.pool"), cell: (provider: Provider) => provider.pool, sort: (provider: Provider) => provider.pool }] : []),
    ...(weights ? [{
      id: "weight", label: t("providers.weight"), numeric: true,
      cell: (provider: Provider) => format.number(provider.weight), sort: (provider: Provider) => provider.weight,
    }] : []),
  ]
  return (
    <>
      {(providers.length > SEARCHED || search) && <SearchBox className="mb-4 max-w-xs" label={t("providers.search")} value={search} onChange={setSearch} />}
      {found.length
        ? <Table opens label={t("nav.providers")} columns={columns} rows={found} scope={search} rowKey={(provider) => provider.id} />
        : <p role="status" className="py-4 text-muted-foreground">{t("providers.noMatch")}</p>}
    </>
  )
}

/** Falls back to the ID for people who may not list the channels. */
function useChannelName() {
  const channels = useChannels()
  return (id: string) => channels.data?.find((channel) => channel.id === id)?.displayName ?? id
}

function Named({ channel, note, children }: { channel: string; note: ReactNode; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 py-1">
      <ChannelIcon id={channel} size={24} />
      <div className="min-w-0">
        <div>{children}</div>
        <div className="text-[13px] font-normal text-muted-foreground">{note}</div>
      </div>
    </div>
  )
}

function Names({ items }: { items: string[] }) {
  const { t } = useTranslation()
  if (!items.length) return <Status tone="caution">{t("providers.nothing")}</Status>
  return (
    <code title={items.join("\n")}>
      {items.slice(0, 2).join(", ")}
      {items.length > 2 && <span className="text-muted-foreground"> {t("providers.others", { count: items.length - 2 })}</span>}
    </code>
  )
}

/** How many there are matters here, and whether any of them needs attention. */
function Accounts({ provider: { credentials } }: { provider: Provider }) {
  const { t } = useTranslation()
  const format = useFormat()
  const upstreams = useUpstreams()
  if (!credentials.length) return <Status tone="caution">{t("providers.nothing")}</Status>
  const failing = credentials.filter(({ id }) => {
    const upstream = upstreams.data?.find((item) => item.credential_id === id)
    return upstream?.enabled && problems(upstream, upstreams.dataUpdatedAt).length > 0
  }).length
  return (
    <span className="inline-flex flex-wrap items-baseline gap-x-3" title={credentials.map(({ id }) => id).join("\n")}>
      <span>{format.number(credentials.length)}</span>
      {failing > 0 && <Status tone="caution">{t("providers.failing", { count: failing })}</Status>}
    </span>
  )
}

function SummaryTable({ items }: { items: ProviderSummary[] }) {
  const { t } = useTranslation()
  const channelName = useChannelName()
  const columns: Column<ProviderSummary>[] = [
    { id: "name", label: t("filter.provider"), primary: true, sort: (item) => item.name, cell: (item) => <Named channel={item.channel} note={channelName(item.channel)}>{item.name}</Named> },
    { id: "state", label: t("providers.state"), aside: true, cell: (item) => (item.enabled ? t("state.enabled") : <Status tone="idle">{t("state.disabled")}</Status>) },
  ]
  return <Table label={t("nav.providers")} columns={columns} rows={items} rowKey={(item) => item.id} />
}
