import { useEffect, useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError } from "@/api/client"
import type { Challenge } from "@/api/types"
import { useFormat } from "@/lib/format"
import { finishLogin, startLogin, type Login } from "@/lib/login"
import { Button, CopyButton, Field } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

interface StepProps<C extends Challenge> {
  login: Login
  challenge: C
  onDone: () => void
  onRestart: () => void
  onClose: () => void
}

/** What the person does at the vendor, after `startLogin`. */
export function SignInDialog({ login, flow, version, onDone, onClose }: {
  login: Login
  flow: string
  version: number | null
  onDone: () => void
  onClose: () => void
}) {
  const [current, setCurrent] = useState(login)
  const restart = () => void startLogin(login.target, flow, version).then(setCurrent, (error: Error) => toast(error.message, "fault"))
  const props = { login: current, onDone, onClose, onRestart: restart }
  return current.challenge.mode === "device_code"
    ? <Device key={current.session} {...props} challenge={current.challenge} />
    : <Browser key={current.session} {...props} challenge={current.challenge} />
}

function Browser({ login: { session, target }, challenge, onDone, onRestart, onClose }: StepProps<Extract<Challenge, { mode: "authorization_code" }>>) {
  const { t } = useTranslation()
  const [callback, setCallback] = useState("")
  const { busy, error, submit } = useSubmit(() => finishLogin(target, session, callback.trim()), onDone)
  const restart = error !== null && !(error instanceof ApiError && error.field === "callback_url")
  return (
    <Dialog title={t("login.title")} onClose={onClose} onSubmit={submit} footer={restart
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
        {challenge.redirect_uri && <li>
          <p>{t("login.approve")} <code className="wrap">{challenge.redirect_uri}</code></p>
        </li>}
        <li>
          <Field label={t(challenge.manual ? "login.manual" : "login.callback")} hint={challenge.manual ? undefined : t("login.callbackHint")}>
            {(field) => <textarea {...field} className="code" rows={3} required spellCheck={false} autoComplete="off"
              value={callback} onChange={(event) => setCallback(event.target.value)} />}
          </Field>
        </li>
      </ol>
      <ErrorText error={error} />
      {restart && <p className="hint">{t("login.used")}</p>}
    </Dialog>
  )
}

function Device({ login: { session, target }, challenge, onDone, onRestart, onClose }: StepProps<Extract<Challenge, { mode: "device_code" }>>) {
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
        const progress = await finishLogin(target, session)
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
    <Dialog title={t("login.title")} onClose={done ? onDone : onClose} footer={
      done ? <Button variant="primary" onClick={onDone}>{t("login.continue")}</Button>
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
