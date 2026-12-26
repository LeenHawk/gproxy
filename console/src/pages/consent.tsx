import { useQuery } from "@tanstack/react-query"
import { useEffect, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import {
  decideAuthorization, decideDevice, readAuthorization, readDevice, type ConsentRequest, type Decision,
} from "@/api/consent"
import { useAccount } from "@/api/queries"
import { useInstanceName } from "@/lib/instance"
import { useRoute } from "@/lib/router"
import { Appearance } from "@/ui/appearance"
import { Button, SelectField, TextField } from "@/ui/controls"
import { useSubmit } from "@/ui/dialog"
import { ErrorState, ErrorText, Loading } from "@/ui/states"
import { Scopes } from "./authorizations"

/** The query exactly as the application wrote it. */
const query = () => window.location.hash.split("?").slice(1).join("?")

function Frame({ title, children }: { title: string; children: ReactNode }) {
  const name = useInstanceName()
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
      {children}
    </main>
  )
}

function Question({ title, request, decide }: {
  title: string
  request: ConsentRequest
  decide: (decision: Decision) => Promise<void>
}) {
  const { t } = useTranslation()
  const account = useAccount()
  const [organization, setOrganization] = useState("")
  const [answer, setAnswer] = useState<Decision["decision"]>("approve")
  const { busy, error, submit } = useSubmit(() => decide({ decision: answer, organization_id: organization || null }), () => {})
  const user = account.data?.account.user_id ?? ""
  const organizations = account.data?.organizations.filter((item) => item.organization.enabled) ?? []
  return (
    <form onSubmit={(event) => {
      event.preventDefault()
      submit()
    }}>
      <h1>{title}</h1>
      <p>{t("authorizations.question", { app: request.client_name || request.client_id, user })}</p>
      <Scopes scopes={request.scopes} />
      {request.redirect_uri && <p className="hint">{t("authorizations.returnsTo")} <code>{request.redirect_uri}</code></p>}
      {organizations.length > 0 && (
        <SelectField label={t("account.actAs")} value={organization} onChange={setOrganization}
          options={[
            { value: "", label: t("account.personal", { user }) },
            ...organizations.map(({ organization: { id, name } }) => ({ value: id, label: name })),
          ]} />
      )}
      <ErrorText error={error} />
      <Button type="submit" variant="primary" busy={busy} onClick={() => setAnswer("approve")}>{t("authorizations.approve")}</Button>
      <Button type="submit" busy={busy} onClick={() => setAnswer("deny")}>{t("authorizations.deny")}</Button>
    </form>
  )
}

export function AuthorizePage() {
  const { t } = useTranslation()
  const [search] = useState(query)
  const request = useQuery({ queryKey: ["consent", search], queryFn: () => readAuthorization(search), retry: false, staleTime: Infinity })
  const target = request.data && "redirect_to" in request.data ? request.data.redirect_to : null
  useEffect(() => {
    if (target) window.location.assign(target)
  }, [target])
  const title = t("authorizations.authorize")
  return (
    <Frame title={title}>
      {request.data && !("redirect_to" in request.data)
        ? <Question title={title} request={request.data} decide={async (decision) => {
            window.location.assign((await decideAuthorization(search, decision)).redirect_to)
          }} />
        : request.error ? <ErrorState error={request.error} /> : <Loading rows={3} />}
    </Frame>
  )
}

export function DevicePage() {
  const { t } = useTranslation()
  const { params } = useRoute()
  const [text, setText] = useState(params.get("user_code") ?? "")
  const [found, setFound] = useState<{ code: string; request: ConsentRequest } | null>(null)
  const [approved, setApproved] = useState<boolean | null>(null)
  const { busy, error, submit } = useSubmit(async () => {
    const code = text.trim()
    setFound({ code, request: await readDevice(code) })
  }, () => {})
  const title = t("authorizations.device")
  return (
    <Frame title={title}>
      {approved !== null
        ? <p role="status">{t(approved ? "authorizations.approved" : "authorizations.denied")}</p>
        : found
          ? <Question title={title} request={found.request} decide={async (decision) => {
              setApproved((await decideDevice(found.code, decision)).approved)
            }} />
          : (
            <form onSubmit={(event) => {
              event.preventDefault()
              submit()
            }}>
              <h1>{title}</h1>
              <TextField required code autoComplete="off" label={t("authorizations.code")} value={text} onChange={setText} />
              <ErrorText error={error} />
              <Button type="submit" variant="primary" busy={busy}>{t("authorizations.continue")}</Button>
            </form>
          )}
    </Frame>
  )
}
