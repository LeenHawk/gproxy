import { Plus } from "lucide-react"
import { useTranslation } from "react-i18next"
import { useChannels, useProviderList } from "@/api/queries"
import type { ConfigDocument, Provider, ProviderSummary } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { equal } from "@/lib/document"
import { useDraft } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { navigate, to, useParams } from "@/lib/router"
import { useStore } from "@/lib/store"
import { Button, Link } from "@/ui/controls"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorState, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { ChannelPicker, SetupPage, setupPath } from "./setup"

export function ProvidersPage() {
  const { t } = useTranslation()
  const { config, document, base, edit, readOnly } = useDraft()
  const [params] = useParams()
  const adding = params.get("new")
  // Listing providers is a smaller right than reading the configuration.
  const denied = config.error !== null && !document
  const list = useProviderList(denied)
  const add = () => navigate(setupPath())
  if (adding !== null && document && !readOnly) {
    return adding ? <SetupPage key={adding} id={adding} document={document} edit={edit} /> : <ChannelPicker />
  }
  return (
    <Page
      title={t("nav.providers")}
      tools={document && <Button variant="primary" disabled={readOnly} onClick={add}>
        <Plus size={16} aria-hidden />{t("providers.add")}
      </Button>}
    >
      {readOnly && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>}
      {document
        ? document.providers.length
          ? <ProviderTable document={document} published={base?.value} />
          : <Empty title={t("providers.empty")} action={<Button disabled={readOnly} onClick={add}>{t("providers.add")}</Button>} />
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
  const channelName = useChannelName()
  const before = new Map(published?.providers.map((provider) => [provider.id, provider]))
  const columns: Column<Provider>[] = [
    {
      id: "name", label: t("filter.provider"), primary: true, sort: (provider) => provider.name,
      cell: (provider) => <>
        <Link to={to("providers", provider.id)}>{provider.name || provider.id}</Link>
        {raw && provider.name !== provider.id && <> <code>{provider.id}</code></>}
        {!equal(provider, before.get(provider.id)) && <em className="edited">{t(before.has(provider.id) ? "draft.edited" : "draft.new")}</em>}
      </>,
    },
    {
      id: "state", label: t("providers.state"), aside: true, sort: (provider) => Number(provider.enabled),
      cell: (provider) => (provider.enabled ? t("state.enabled") : <Status tone="idle">{t("state.disabled")}</Status>),
    },
    { id: "channel", label: t("providers.channel"), cell: (provider) => channelName(provider.channel), sort: (provider) => channelName(provider.channel) },
    { id: "models", label: t("providers.models"), cell: (provider) => <Names items={Object.keys(provider.models)} /> },
    { id: "credentials", label: t("nav.credentials"), cell: (provider) => <Names items={provider.credentials.map((item) => item.id)} /> },
    { id: "pool", label: t("providers.pool"), cell: (provider) => provider.pool, sort: (provider) => provider.pool },
    { id: "weight", label: t("providers.weight"), numeric: true, cell: (provider) => format.number(provider.weight), sort: (provider) => provider.weight },
  ]
  return <Table label={t("nav.providers")} columns={columns} rows={document.providers} rowKey={(provider) => provider.id} />
}

/** Falls back to the ID for people who may not list the channels. */
function useChannelName() {
  const channels = useChannels()
  return (id: string) => channels.data?.find((channel) => channel.id === id)?.displayName ?? id
}

function Names({ items }: { items: string[] }) {
  const { t } = useTranslation()
  if (!items.length) return <Status tone="caution">{t("providers.nothing")}</Status>
  const shown = items.slice(0, 3).join(", ")
  return <span title={items.join(", ")}>{shown}{items.length > 3 && ` ${t("providers.others", { count: items.length - 3 })}`}</span>
}

function SummaryTable({ items }: { items: ProviderSummary[] }) {
  const { t } = useTranslation()
  const channelName = useChannelName()
  const columns: Column<ProviderSummary>[] = [
    { id: "name", label: t("filter.provider"), primary: true, cell: (item) => item.name, sort: (item) => item.name },
    { id: "state", label: t("providers.state"), aside: true, cell: (item) => t(item.enabled ? "state.enabled" : "state.disabled") },
    { id: "channel", label: t("providers.channel"), cell: (item) => channelName(item.channel), sort: (item) => channelName(item.channel) },
  ]
  return <Table label={t("nav.providers")} columns={columns} rows={items} rowKey={(item) => item.id} />
}
