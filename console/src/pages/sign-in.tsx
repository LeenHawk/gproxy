import { useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, sessionExpired, signIn } from "@/api/client"
import { LANGUAGES, setLanguage, type Language } from "@/i18n"
import { useStore } from "@/lib/store"
import { Button, SelectField, TextField } from "@/ui/controls"
import { useSubmit } from "@/ui/dialog"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"

export function SignInPage() {
  const { t, i18n } = useTranslation()
  const [token, setToken] = useState("")
  const expired = useStore(sessionExpired)
  const { busy, error, submit } = useSubmit(() => signIn(token.trim()), () => setToken(""))
  const rejected = error instanceof ApiError && error.kind === "session"
  return (
    <main className="sign-in">
      <svg className="sign-in-tracks" viewBox="0 0 320 96" aria-hidden>
        <path d="M0 24H96L144 48H320M0 72H96L144 48M184 48L208 24H320M184 48L208 72H320" />
        <path className="set" d="M0 24H96L144 48H184L208 72H320" />
      </svg>
      <form onSubmit={(event) => {
        event.preventDefault()
        submit()
      }}>
        <h1>{t("signIn.title")}</h1>
        {expired && !error && <p><Status tone="caution">{t("signIn.expired")}</Status></p>}
        <TextField
          code autoFocus required type="password" name="token" label={t("signIn.token")}
          hint={<>{t("signIn.hint")} <code>gpmux-data/admin.token</code></>}
          error={rejected ? t("signIn.rejected") : undefined}
          value={token} onChange={setToken}
        />
        {!rejected && <ErrorText error={error} />}
        <Button type="submit" variant="primary" busy={busy}>{t("signIn.action")}</Button>
        <p className="hint">{t("signIn.storage")}</p>
      </form>
      <SelectField label={t("account.language")} value={i18n.language}
        options={Object.entries(LANGUAGES).map(([value, label]) => ({ value, label }))}
        onChange={(value) => void setLanguage(value as Language)} />
    </main>
  )
}
