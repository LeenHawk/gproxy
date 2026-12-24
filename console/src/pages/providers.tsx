import { Plus } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useProviderList } from "@/api/queries"
import type { ConfigDocument, Provider, ProviderSummary } from "@/api/types"
import { equal } from "@/lib/document"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { navigate, to } from "@/lib/router"
import { Button, Link, TextField } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorState, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"

export function ProvidersPage() {
  const { t } = useTranslation()
  const { config, document, base, edit, readOnly } = useDraft()
  const [adding, setAdding] = useState(false)
  // Listing providers is a smaller right than reading the configuration.
  const denied = config.error !== null && !document
  const list = useProviderList(denied)
  return (
    <Page
      title={t("nav.providers")}
      note={t("providers.note")}
      tools={document && <Button variant="primary" disabled={readOnly} onClick={() => setAdding(true)}>
        <Plus size={16} aria-hidden />{t("providers.add")}
      </Button>}
    >
      {readOnly && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>}
      {document
        ? document.providers.length
          ? <ProviderTable document={document} published={base?.value} />
          : <Empty title={t("providers.empty")} action={<Button onClick={() => setAdding(true)}>{t("providers.add")}</Button>}>
              <p>{t("providers.emptyBody")}</p>
            </Empty>
        : denied && list.data
          ? <Section title={t("providers.visible")} note={t("providers.visibleNote")}><SummaryTable items={list.data.items} /></Section>
          : denied && list.error ? <ErrorState error={config.error} permission="view_configuration" retry={() => void config.refetch()} />
            : <Loaded result={config} rows={6}>{() => null}</Loaded>}
      {adding && document && <AddProvider document={document} edit={edit} onClose={() => setAdding(false)} />}
    </Page>
  )
}

function ProviderTable({ document, published }: { document: ConfigDocument; published?: ConfigDocument }) {
  const { t } = useTranslation()
  const format = useFormat()
  const before = new Map(published?.providers.map((provider) => [provider.id, provider]))
  const columns: Column<Provider>[] = [
    {
      id: "name", label: t("filter.provider"), primary: true, sort: (provider) => provider.name,
      cell: (provider) => <>
        <Link to={to("providers", provider.id)}>{provider.name || provider.id}</Link>
        {provider.name !== provider.id && <> <code>{provider.id}</code></>}
        {!equal(provider, before.get(provider.id)) && <em className="edited">{t(before.has(provider.id) ? "draft.edited" : "draft.new")}</em>}
      </>,
    },
    {
      id: "state", label: t("providers.state"), aside: true, sort: (provider) => Number(provider.enabled),
      cell: (provider) => (provider.enabled ? t("state.enabled") : <Status tone="idle">{t("state.disabled")}</Status>),
    },
    { id: "channel", label: t("providers.channel"), cell: (provider) => provider.channel, sort: (provider) => provider.channel },
    { id: "models", label: t("providers.models"), cell: (provider) => <Names items={Object.keys(provider.models)} /> },
    { id: "credentials", label: t("nav.credentials"), cell: (provider) => <Names items={provider.credentials.map((item) => item.id)} /> },
    { id: "pool", label: t("providers.pool"), cell: (provider) => provider.pool, sort: (provider) => provider.pool },
    { id: "weight", label: t("providers.weight"), numeric: true, cell: (provider) => format.number(provider.weight), sort: (provider) => provider.weight },
  ]
  return <Table label={t("nav.providers")} columns={columns} rows={document.providers} rowKey={(provider) => provider.id} />
}

function Names({ items }: { items: string[] }) {
  const { t } = useTranslation()
  if (!items.length) return <Status tone="caution">{t("providers.nothing")}</Status>
  const shown = items.slice(0, 3).join(", ")
  return <span title={items.join(", ")}>{shown}{items.length > 3 && ` ${t("providers.others", { count: items.length - 3 })}`}</span>
}

function SummaryTable({ items }: { items: ProviderSummary[] }) {
  const { t } = useTranslation()
  const columns: Column<ProviderSummary>[] = [
    { id: "name", label: t("filter.provider"), primary: true, cell: (item) => item.name, sort: (item) => item.name },
    { id: "state", label: t("providers.state"), aside: true, cell: (item) => t(item.enabled ? "state.enabled" : "state.disabled") },
    { id: "channel", label: t("providers.channel"), cell: (item) => item.channel, sort: (item) => item.channel },
  ]
  return <Table label={t("nav.providers")} columns={columns} rows={items} rowKey={(item) => item.id} />
}

/** Generic wire formats of the host, next to the vendor catalog. */
export function useChannelIds(): string[] {
  const channels = useChannels()
  return [...new Set(["openai", "claude", "gemini", ...(channels.data?.map((channel) => channel.id) ?? [])])]
}

function AddProvider({ document, edit, onClose }: { document: ConfigDocument; edit: Edit; onClose: () => void }) {
  const { t } = useTranslation()
  const [id, setId] = useState("")
  const [channel, setChannel] = useState("")
  const [profile, setProfile] = useState("")
  const taken = document.providers.some((provider) => provider.id === id.trim())
  const channels = useChannelIds()
  const add = () => {
    const provider: Provider = {
      id: id.trim(), name: id.trim(), enabled: true, channel: channel.trim(), pool: "default", weight: null,
      credentials: [], models: {}, profile: profile.trim() || id.trim(),
    }
    edit((current) => ({ ...current, providers: [...current.providers, provider] }))
    onClose()
    navigate(to("providers", provider.id))
  }
  return (
    <Dialog title={t("providers.add")} onClose={onClose} onSubmit={() => !taken && add()} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" disabled={taken}>{t("providers.continue")}</Button>
    </>}>
      <TextField code required label={t("providers.id")} hint={t("providers.idHint")} value={id} onChange={setId}
        error={taken ? t("providers.taken") : undefined} />
      <TextField code required label={t("providers.channel")} value={channel} onChange={setChannel} suggestions={channels}
        hint={<Link to="/channels">{t("providers.channelHint")}</Link>} />
      <TextField code label={t("providers.profile")} hint={t("providers.profileHint")} placeholder={id} value={profile} onChange={setProfile} />
    </Dialog>
  )
}
