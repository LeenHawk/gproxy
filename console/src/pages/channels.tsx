import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useConfig } from "@/api/queries"
import { CHANNEL_CAPABILITIES, type Channel } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { useLabel, spoken } from "@/lib/label"
import { to } from "@/lib/router"
import { useFlows } from "@/lib/login"
import { methodsOf } from "@/lib/material"
import { settingsOf, type Setting } from "@/lib/settings"
import { useStore } from "@/lib/store"
import { Link, TextField } from "@/ui/controls"
import { useKindName } from "@/ui/material-form"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { setupPath } from "./setup"

export function ChannelsPage() {
  const { t } = useTranslation()
  const channels = useChannels()
  const config = useConfig()
  const [search, setSearch] = useState("")
  const usedBy = (channel: Channel) => config.data?.value.providers.filter((provider) => provider.channel === channel.id) ?? []
  const words = search.toLowerCase().trim()
  const columns: Column<Channel>[] = [
    {
      id: "name", label: t("providers.channel"), primary: true, sort: (channel) => channel.displayName,
      cell: (channel) => <><Link to={to("channels", channel.id)}>{channel.displayName}</Link> <code>{channel.id}</code></>,
    },
    { id: "used", label: t("channels.used"), sort: (channel) => usedBy(channel).length, cell: (channel) => usedBy(channel).map((provider) => provider.name).join(", ") || "–" },
    { id: "login", label: t("channels.login"), cell: (channel) => <LoginModes channel={channel} /> },
    ...(["quotaQuery", "refresh", "websocket"] as const).map((name): Column<Channel> => ({
      id: name, label: t(`capability.${name}`), sort: (channel) => Number(!channel.capabilities[name]),
      cell: (channel) => (channel.capabilities[name] ? t("state.yes") : <span className="faint">{t("state.no")}</span>),
    })),
  ]
  return (
    <Page title={t("nav.channels")} note={t("channels.note")}>
      <Loaded result={channels} permission="manage_credentials" rows={12}>
        {(items) => {
          const found = items.filter((item) => `${item.id} ${item.displayName}`.toLowerCase().includes(words))
          return (
            <>
              <div className="filter-bar"><TextField type="search" label={t("channels.search")} value={search} onChange={setSearch} /></div>
              <p className="coverage" aria-live="polite">{t("channels.count", { count: found.length })}</p>
              {found.length
                ? <Table label={t("nav.channels")} columns={columns} rows={found} rowKey={(channel) => channel.id} />
                : <Empty title={t("channels.none")} />}
            </>
          )
        }}
      </Loaded>
    </Page>
  )
}

function LoginModes({ channel }: { channel: Channel }) {
  const kindName = useKindName()
  return methodsOf(channel).map(({ id }) => kindName(channel, id)).join(", ")
}

export function ChannelPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const channels = useChannels()
  const channel = channels.data?.find((item) => item.id === id)
  return (
    <Page title={channel?.displayName ?? id} back={{ to: "/channels", label: t("nav.channels") }} note={<code>{id}</code>}
      tools={channel && <Link className="button primary" to={setupPath(id)}>{t("channels.setup")}</Link>}>
      <Loaded result={channels} permission="manage_credentials">
        {() => channel ? <ChannelDetail channel={channel} /> : <Empty title={t("channels.none")} />}
      </Loaded>
    </Page>
  )
}

function ChannelDetail({ channel }: { channel: Channel }) {
  const { t } = useTranslation()
  const text = useLabel()
  const raw = useStore(advanced)
  const flows = useFlows(channel)
  const columns: Column<Setting>[] = [
    {
      id: "name", label: t("channels.key"), primary: true, sort: (item) => item.name,
      cell: ({ name }) => <>{text(`setting.${name}`, spoken(name))}{raw && <> <code>{name}</code></>}</>,
    },
    { id: "required", label: t("channels.required"), aside: true, cell: (item) => (item.required ? t("channels.required") : <span className="faint">{t("channels.optional")}</span>) },
    { id: "group", label: t("channels.group"), cell: (item) => t(`group.${item.group}`), sort: (item) => item.group },
    {
      id: "description", label: t("channels.description"),
      cell: ({ name, description }) => <span className="wrap">{text(`settingHint.${name}`, "") || <span lang="en">{description}</span>}</span>,
    },
  ]
  return (
    <>
      <Section title={t("channels.abilities")}>
        <Facts items={[
          [t("channels.login"), <LoginModes key="l" channel={channel} />],
          ...(flows.length > 1 ? [[t("login.variant"), flows.map((item) => item.label).join(", ")] as [string, string]] : []),
          ...CHANNEL_CAPABILITIES.map((name): [string, string] => [t(`capability.${name}`), t(channel.capabilities[name] ? "state.yes" : "state.no")]),
        ]} />
      </Section>
      <Section title={t("channels.settings")} note={t("channels.settingsNote")}>
        <Table label={t("channels.settings")} columns={columns} rows={settingsOf(channel)} rowKey={(item) => item.name} />
      </Section>
    </>
  )
}
