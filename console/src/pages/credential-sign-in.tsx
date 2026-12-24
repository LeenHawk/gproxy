import { useEffect, useState } from "react"
import { useTranslation } from "react-i18next"
import { request } from "@/api/client"
import { useChannels, useConfig, useCredentials } from "@/api/queries"
import type { Challenge, LoginProgress, LoginStarted } from "@/api/types"
import { queryClient } from "@/api/queries"
import { useFormat } from "@/lib/format"
import { navigate, to } from "@/lib/router"
import { Button, CopyButton, Field, SelectField, TextField } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

interface Target {
  profile: string
  credential: string
}

const accountPath = ({ profile, credential }: Target, action: string) =>
  `/operator/profiles/${encodeURIComponent(profile)}/credentials/${encodeURIComponent(credential)}/${action}`

/** Sign in to a vendor account and store the result as a credential. */
export function SignInDialog({ credential, onClose }: { credential?: string; onClose: () => void }) {
  const { t } = useTranslation()
  const [started, setStarted] = useState<(LoginStarted & { target: Target }) | null>(null)
  const done = (id: string) => {
    for (const key of ["credentials", "upstreams"]) void queryClient.invalidateQueries({ queryKey: [key] })
    toast(t("login.done", { id }))
    onClose()
    navigate(to("credentials", id))
  }
  if (!started) return <Start credential={credential} onStart={setStarted} onClose={onClose} />
  const props = { ...started, onDone: done, onClose, onRestart: () => setStarted(null) }
  return started.challenge.mode === "device_code"
    ? <Device {...props} challenge={started.challenge} />
    : <Browser {...props} challenge={started.challenge} />
}

function Start({ credential, onStart, onClose }: {
  credential?: string
  onStart: (started: LoginStarted & { target: Target }) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const channels = useChannels()
  const config = useConfig()
  const credentials = useCredentials()
  const [id, setId] = useState(credential ?? "")
  const bound = config.data?.value.providers.find((provider) => provider.credentials.some((item) => item.id === id.trim()))
  const [typedProfile, setProfile] = useState<string | null>(null)
  const [typedChannel, setChannel] = useState<string | null>(null)
  const [typedFlow, setFlow] = useState("")
  const profile = typedProfile ?? bound?.profile ?? ""
  const channelId = typedChannel ?? bound?.channel ?? ""

  const offered = (channels.data ?? []).filter((item) => item.loginModes.some((mode) => mode !== "api_key"))
  const channel = offered.find((item) => item.id === channelId)
  const flows = channel?.loginVariants.length
    ? channel.loginVariants.map((item) => ({ value: `${item.mode}/${item.id}`, label: `${item.label} (${t(`loginMode.${item.mode}`)})` }))
    : (channel?.loginModes ?? []).filter((mode) => mode !== "api_key").map((mode) => ({ value: `${mode}/`, label: t(`loginMode.${mode}`) }))
  const flow = flows.find((item) => item.value === typedFlow)?.value ?? flows[0]?.value ?? ""
  const version = credentials.data?.find((item) => item.id === id.trim())?.version ?? null

  const { busy, error, submit } = useSubmit(async () => {
    const [mode, variant] = flow.split("/", 2)
    const target = { profile: profile.trim(), credential: id.trim() }
    const started = await request<LoginStarted>("POST", accountPath(target, "login"), {
      body: { flow: { mode, ...(variant ? { variant } : {}) }, expected_version: version },
    })
    onStart({ ...started, target })
  }, () => {})

  return (
    <Dialog title={t("login.title")} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy} disabled={!flow}>{t("login.start")}</Button>
    </>}>
      <TextField code required label={t("credentials.id")} value={id} onChange={setId} readOnly={credential !== undefined}
        suggestions={credentials.data?.map((item) => item.id)}
        hint={version === null ? t("login.creates") : t("login.replaces", { version })} />
      <TextField code required label={t("providers.profile")} hint={t("login.profileHint")} value={profile} onChange={setProfile} />
      <SelectField required label={t("providers.channel")} value={channel?.id ?? ""} onChange={setChannel}
        options={[{ value: "", label: t("login.chooseChannel") }, ...offered.map((item) => ({ value: item.id, label: item.displayName }))]} />
      {flows.length > 0 && <SelectField label={t("login.method")} value={flow} options={flows} onChange={setFlow} />}
      <ErrorText error={error} />
    </Dialog>
  )
}

interface StepProps<C extends Challenge> {
  session: string
  target: Target
  challenge: C
  onDone: (id: string) => void
  onRestart: () => void
  onClose: () => void
}

const finish = (target: Target, session: string, callback_url?: string) =>
  request<LoginProgress>("POST", accountPath(target, "finish"), { body: { session, ...(callback_url ? { callback_url } : {}) } })

function Browser({ session, target, challenge, onDone, onRestart, onClose }: StepProps<Extract<Challenge, { mode: "authorization_code" }>>) {
  const { t } = useTranslation()
  const [callback, setCallback] = useState("")
  const { busy, error, submit } = useSubmit(() => finish(target, session, callback.trim()), () => onDone(target.credential))
  return (
    <Dialog title={t("login.title")} onClose={onClose} onSubmit={submit} footer={error
      ? <Button variant="primary" onClick={onRestart}>{t("login.restart")}</Button>
      : <><Button onClick={onClose}>{t("action.cancel")}</Button>
          <Button type="submit" variant="primary" busy={busy}>{t("login.finish")}</Button></>}>
      <ol className="steps">
        <li>
          <p>{t("login.openPage")}</p>
          <div className="actions">
            <a className="button outline" href={challenge.authorize_url} target="_blank" rel="noopener noreferrer">{t("login.openLink")}</a>
            <CopyButton value={challenge.authorize_url} label={t("login.copyLink")} />
          </div>
        </li>
        <li>
          <p>{t("login.approve")} <code className="wrap">{challenge.redirect_uri}</code></p>
        </li>
        <li>
          <Field label={t("login.callback")} hint={t("login.callbackHint")}>
            {(field) => <textarea {...field} className="code" rows={3} required spellCheck={false} autoComplete="off"
              value={callback} onChange={(event) => setCallback(event.target.value)} />}
          </Field>
        </li>
      </ol>
      <ErrorText error={error} />
      {error !== null && <p className="hint">{t("login.used")}</p>}
    </Dialog>
  )
}

function Device({ session, target, challenge, onDone, onRestart, onClose }: StepProps<Extract<Challenge, { mode: "device_code" }>>) {
  const { t } = useTranslation()
  const format = useFormat()
  const [error, setError] = useState<unknown>(null)
  const [done, setDone] = useState(false)
  // The gateway asks the vendor, at most as often as the vendor allows.
  useEffect(() => {
    let stopped = false
    let timer = 0
    const poll = async () => {
      try {
        const progress = await finish(target, session)
        if (stopped) return
        if (progress.status === "ready") setDone(true)
        else wait(progress.interval_secs)
      } catch (reason) {
        if (!stopped) setError(reason)
      }
    }
    const wait = (seconds: number) => {
      timer = window.setTimeout(() => void poll(), Math.max(1, seconds) * 1000)
    }
    wait(challenge.interval_secs)
    return () => {
      stopped = true
      clearTimeout(timer)
    }
  }, [target, session, challenge])
  const uri = challenge.verification_uri_complete ?? challenge.verification_uri
  return (
    <Dialog title={t("login.title")} onClose={onClose} footer={
      done ? <Button variant="primary" onClick={() => onDone(target.credential)}>{t("login.show")}</Button>
        : error ? <Button variant="primary" onClick={onRestart}>{t("login.restart")}</Button>
          : <Button onClick={onClose}>{t("action.cancel")}</Button>
    }>
      <p>{t("login.enterCode")}</p>
      <output className="user-code">{challenge.user_code}</output>
      <div className="actions">
        <a className="button outline" href={uri} target="_blank" rel="noopener noreferrer">{t("login.openLink")}</a>
        <CopyButton value={challenge.user_code} label={t("login.copyCode")} />
      </div>
      <p className="wrap"><code>{challenge.verification_uri}</code></p>
      <div aria-live="polite">
        {done ? <Status tone="clear">{t("login.done", { id: target.credential })}</Status>
          : !error && <Status tone="idle">
              {t("login.waiting")} {challenge.expires_at_ms && t("login.expires", { time: format.relative(challenge.expires_at_ms) })}
            </Status>}
      </div>
      <ErrorText error={error} />
    </Dialog>
  )
}

export { accountPath }
