import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useConfig } from "@/api/queries"
import { CHANNEL_CAPABILITIES, type Channel } from "@/api/types"
import { to } from "@/lib/router"
import { CopyButton, Link, TextField } from "@/ui/controls"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"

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
  const { t } = useTranslation()
  return channel.loginModes.map((mode) => t(`loginMode.${mode}`)).join(", ") || t("loginMode.import")
}

export function ChannelPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const channels = useChannels()
  const channel = channels.data?.find((item) => item.id === id)
  return (
    <Page title={channel?.displayName ?? id} back={{ to: "/channels", label: t("nav.channels") }} note={<code>{id}</code>}>
      <Loaded result={channels} permission="manage_credentials">
        {() => channel ? <ChannelDetail channel={channel} /> : <Empty title={t("channels.none")} />}
      </Loaded>
    </Page>
  )
}

function ChannelDetail({ channel }: { channel: Channel }) {
  const { t } = useTranslation()
  const snippet = [
    `[profiles.${channel.id}]`,
    `channel = "${channel.id}"`,
    `credential_ids = ["${channel.id}-1"]`,
    ...channel.configKeys.filter((key) => key.required).map((key) => key.name === "base_url"
      ? `base_url = "${key.placeholder ?? "https://"}"`
      : `# channel_config = { ${key.name} = … }`),
  ].join("\n")
  const columns: Column<Channel["configKeys"][number]>[] = [
    { id: "name", label: t("channels.key"), primary: true, cell: (key) => <code>{key.name}</code>, sort: (key) => key.name },
    { id: "required", label: t("channels.required"), aside: true, cell: (key) => (key.required ? t("channels.required") : <span className="faint">{t("channels.optional")}</span>) },
    { id: "kind", label: t("channels.kind"), cell: (key) => <code>{key.kind}</code> },
    { id: "description", label: t("channels.description"), cell: (key) => <span lang="en" className="wrap">{key.description}</span> },
  ]
  return (
    <>
      <Section title={t("channels.abilities")}>
        <Facts items={[
          [t("channels.login"), <LoginModes key="l" channel={channel} />],
          ...(channel.loginVariants.length ? [[t("login.variant"), channel.loginVariants.map((item) => item.label).join(", ")] as [string, string]] : []),
          [t("channels.kinds"), <code key="k">{channel.credentialKinds.join(", ") || "–"}</code>],
          ...CHANNEL_CAPABILITIES.map((name): [string, string] => [t(`capability.${name}`), t(channel.capabilities[name] ? "state.yes" : "state.no")]),
        ]} />
      </Section>
      <Section title={t("channels.profile")} note={t("provider.profileNote")} tools={<CopyButton value={snippet} label={t("copy.action")} />}>
        <pre className="snippet">{snippet}</pre>
      </Section>
      <Section title={t("channels.settings")} note={t("channels.settingsNote")}>
        <Table label={t("channels.settings")} columns={columns} rows={channel.configKeys} rowKey={(key) => key.name} />
      </Section>
    </>
  )
}
