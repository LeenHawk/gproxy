import { useQuery } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { REPOSITORY, SPONSORS } from "@/lib/instance"
import { Facts, Page, Section } from "@/ui/page"
import { Loaded } from "@/ui/states"

export function AboutPage() {
  const { t } = useTranslation()
  const build = useQuery({ queryKey: ["build"], queryFn: ({ signal }) => call("GET /operator/build", { signal }), staleTime: Infinity })
  const link = (href: string, label: string) => <a className="link" href={href} target="_blank" rel="noopener noreferrer">{label}</a>
  return (
    <Page title={t("instance.about")} note={t("instance.description")}>
      <Section title={t("maintenance.version")}>
        <Loaded result={build} rows={2}>
          {({ version, commit, channel }) => (
            <Facts items={[
              [t("maintenance.version"), version],
              ...(commit ? [[t("maintenance.commit"), <code key="commit">{commit}</code>] as [string, React.ReactNode]] : []),
              ...(channel ? [[t("maintenance.channel"), t(`maintenance.channel_${channel}`)] as [string, string]] : []),
            ]} />
          )}
        </Loaded>
      </Section>
      <Section title={t("instance.licences")}>
        <Facts items={[
          ["gyrcora", link(`${REPOSITORY}/blob/main/LICENSE`, "AGPL-3.0-or-later")],
        ]} />
        <p className="hint">{t("instance.components")}</p>
      </Section>
      <Section title={t("instance.links")}>
        <ul className="link-list">
          <li>{link(REPOSITORY, t("instance.source"))}</li>
          <li>{link(`${REPOSITORY}/releases`, t("maintenance.notes"))}</li>
          <li>{link(`${REPOSITORY}/issues`, t("instance.issues"))}</li>
          <li>{link(SPONSORS, t("instance.sponsor"))}</li>
        </ul>
      </Section>
    </Page>
  )
}
