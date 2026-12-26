import { useEffect, useState } from "react"
import { useTranslation } from "react-i18next"
import { useQuery } from "@tanstack/react-query"
import { ApiError, call, sessionExpired, signIn } from "@/api/client"
import { useInstanceName } from "@/lib/instance"
import { useStore } from "@/lib/store"
import { Appearance } from "@/ui/appearance"
import { Button, TextField } from "@/ui/controls"
import { useSubmit } from "@/ui/dialog"
import { InstanceFooter } from "@/ui/instance-footer"
import { ErrorText } from "@/ui/states"

export function SignInPage() {
  const [setup, setSetup] = useState(false)
  const name = useInstanceName()
  const { t } = useTranslation()
  const title = t(setup ? "users.first" : "signIn.action")
  useEffect(() => {
    document.title = `${title} – ${name}`
  }, [title, name])
  return (
    <main className="sign-in">
      <header>
        <img src={`${import.meta.env.BASE_URL}icon.svg`} alt="" width="28" height="28" />
        {name}
        <Appearance />
      </header>
      <LoginForm key={String(setup)} setup={setup} switchMode={() => setSetup(!setup)} />
      <InstanceFooter />
    </main>
  )
}

function LoginForm({ setup, switchMode }: { setup: boolean; switchMode: () => void }) {
  const { t } = useTranslation()
  const [username, setUsername] = useState("admin")
  const [password, setPassword] = useState("")
  const [key, setKey] = useState("")
  const expired = useStore(sessionExpired)
  const initial = useQuery({
    queryKey: ["setup"],
    queryFn: ({ signal }) => call("GET /operator/setup", { signal }),
    staleTime: Infinity,
  })
  const { busy, error, submit } = useSubmit(
    () => signIn(username.trim(), password, setup ? key.trim() : undefined),
    () => setPassword(""),
  )
  const rejected = error instanceof ApiError && error.kind === "session"
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault()
        submit()
      }}
    >
      <h1>{t(setup ? "users.first" : "signIn.action")}</h1>
      {expired && !error && <p role="alert">{t("signIn.expired")}</p>}
      {setup ? (
        <TextField
          required
          type="password"
          autoComplete="off"
          label={t("users.bootstrap")}
          value={key}
          onChange={setKey}
        />
      ) : (
        <TextField
          required
          name="username"
          autoComplete="username"
          label={t("users.username")}
          value={username}
          onChange={setUsername}
        />
      )}
      <TextField
        required
        name="password"
        type="password"
        autoComplete={setup ? "new-password" : "current-password"}
        minLength={setup ? 8 : undefined}
        maxLength={1024}
        placeholder={setup ? t("users.minLength") : undefined}
        label={t("users.password")}
        error={rejected ? t(setup ? "signIn.rejected" : "users.wrong") : undefined}
        value={password}
        onChange={setPassword}
      />
      {!rejected && <ErrorText error={error} />}
      <Button type="submit" variant="primary" busy={busy}>
        {t(setup ? "users.setup" : "signIn.action")}
      </Button>
      {(setup || initial.data) && (
        <Button variant="quiet" onClick={switchMode}>
          {t(setup ? "signIn.action" : "users.first")}
        </Button>
      )}
    </form>
  )
}
