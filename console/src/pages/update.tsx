import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import { useAction } from "@/api/queries"
import { UpdateChannelValues, type MaintenanceState, type UpdateChannel, type UpdateOffer } from "@/api/types"
import { Meter } from "@/charts/meter"
import { useFormat } from "@/lib/format"
import { REPOSITORY } from "@/lib/instance"
import { AnnouncementList, useAnnouncements } from "@/ui/announcements"
import { Button } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Facts, Page, Section } from "@/ui/page"
import { ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"

export function UpdatePage() {
  const { t } = useTranslation()
  const [restarting, setRestarting] = useState(false)
  const state = useQuery({
    queryKey: ["maintenance"],
    queryFn: ({ signal }) => call("GET /operator/maintenance", { signal }),
    refetchInterval: ({ state: { data } }) => restarting ? 1000 : data?.progress ? 500 : false,
  })
  const announcements = useAnnouncements()
  return (
    <Page title={t("nav.update")}>
      {restarting
        ? <p role="status"><Status tone="caution">{t("maintenance.restarting")}</Status></p>
        : <Loaded result={state} permission="view_configuration">{(data) => <Maintenance state={data} onRestart={() => setRestarting(true)} />}</Loaded>}
      {(announcements.error || !!announcements.data?.length) && <Section title={t("maintenance.announcements")}>
        <Loaded result={announcements} permission="view_configuration" rows={2}>{(notices) => <AnnouncementList notices={notices} />}</Loaded>
      </Section>}
    </Page>
  )
}

function Maintenance({ state, onRestart }: { state: MaintenanceState; onRestart: () => void }) {
  const { t } = useTranslation()
  const [asking, setAsking] = useState<"restart" | "rollback" | null>(null)
  const rollback = useAction(() => call("POST /operator/maintenance/rollback"), ["maintenance"])
  const { version, commit, channel } = state.build
  const busy = state.progress !== null
  return (
    <>
      <Section title={t("maintenance.version")} tools={<>
        {state.rollback && <Button disabled={busy} onClick={() => setAsking("rollback")}>{t("maintenance.rollback")}</Button>}
        {state.restart && <Button variant={state.replaced ? "primary" : "outline"} disabled={busy} onClick={() => setAsking("restart")}>{t("maintenance.restart")}</Button>}
      </>}>
        <Facts items={[
          [t("maintenance.version"), version],
          ...(commit ? [[t("maintenance.commit"), <code key="commit">{commit}</code>] as [string, React.ReactNode]] : []),
          ...(state.refusal
            ? [...(channel ? [[t("maintenance.channel"), t(`maintenance.channel_${channel}`)] as [string, string]] : []),
              [t("maintenance.update"), <>{state.offer && <><Offer offer={state.offer} /><br /></>}{t(`maintenance.refusal_${state.refusal}`)}</>] as [string, React.ReactNode]]
            : [[t("maintenance.channel"), <Updater key="update" state={state} />] as [string, React.ReactNode]]),
        ]} />
        {state.replaced && <p role="status"><Status tone="caution">{t("maintenance.replaced")}</Status></p>}
        {!state.restart && <p>{t("maintenance.noRestart")}</p>}
      </Section>
      {asking === "restart" && (
        <Confirm title={t("maintenance.restart")} action={t("maintenance.restart")} onClose={() => setAsking(null)}
          run={async () => {
            await call("POST /operator/maintenance/restart")
            onRestart()
          }}>
          <p>{t("maintenance.restartConfirm")}</p>
        </Confirm>
      )}
      {asking === "rollback" && (
        <Confirm title={t("maintenance.rollback")} action={t("maintenance.rollback")} onClose={() => setAsking(null)} run={() => rollback.mutateAsync()}>
          <p>{t("maintenance.rollbackConfirm")}</p>
        </Confirm>
      )}
    </>
  )
}

function Offer({ offer }: { offer: UpdateOffer }) {
  const { t } = useTranslation()
  return (
    <>
      {t("maintenance.available", { version: `${offer.version} (${offer.commit.slice(0, 12)})` })}{" "}
      <a className="link" href={`${REPOSITORY}/releases`} target="_blank" rel="noopener noreferrer">{t("maintenance.notes")}</a>
    </>
  )
}

function Updater({ state }: { state: MaintenanceState }) {
  const { t } = useTranslation()
  const format = useFormat()
  const [channel, setChannel] = useState<UpdateChannel>(state.build.channel ?? "release")
  const [asking, setAsking] = useState(false)
  const check = useAction((channel: UpdateChannel) => call("POST /operator/maintenance/check", { body: { channel } }), [])
  const install = useAction((commit: string) => call("POST /operator/maintenance/install", { body: { commit } }), ["maintenance"])
  const { progress } = state
  const offer = check.isSuccess ? check.data : state.offer?.channel === channel ? state.offer : null
  if (progress) {
    const label = t(`maintenance.phase_${progress.phase}`)
    return (
      <div className="stack" role="status">
        <p>{label}{progress.total > 0 && ` ${format.bytes(progress.received)} / ${format.bytes(progress.total)}`}</p>
        {progress.total > 0 && <Meter share={progress.received / progress.total} label={label} />}
      </div>
    )
  }
  return (
    <div className="stack">
      <div className="actions">
        <select className="update-channel" aria-label={t("maintenance.channel")} value={channel} onChange={(event) => {
          setChannel(event.target.value as UpdateChannel)
          check.reset()
        }}>
          {UpdateChannelValues.map((value) => <option key={value} value={value}>{t(`maintenance.channel_${value}`)}</option>)}
        </select>
        <Button busy={check.isPending} onClick={() => check.mutate(channel)}>{t("maintenance.check")}</Button>
        {offer && !state.replaced && <Button variant="primary" onClick={() => setAsking(true)}>{t("maintenance.install")}</Button>}
        <span role="status">
          {offer ? <Offer offer={offer} /> : check.isSuccess && t("maintenance.latest")}
        </span>
      </div>
      <ErrorText error={check.error} />
      {state.error && <ErrorText error={new ApiError("unexpected", 0, state.error)} />}
      {asking && offer && (
        <Confirm title={t("maintenance.install")} action={t("maintenance.install")} onClose={() => setAsking(false)} run={() => install.mutateAsync(offer.commit)}>
          <p>{t("maintenance.installConfirm", { version: offer.version })}</p>
        </Confirm>
      )}
    </div>
  )
}
