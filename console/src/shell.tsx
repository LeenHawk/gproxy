import { Activity, ChartColumn, Menu as MenuIcon, Route, Waypoints, type LucideIcon } from "lucide-react"
import { useEffect, useId, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { session, signOut } from "./api/client"
import { useAccount } from "./api/queries"
import { hosted } from "./api/transport"
import { LANGUAGES, setLanguage, type Language } from "./i18n"
import type en from "./i18n/en.json"
import { draft, useDraft } from "./lib/draft"
import { useFormat } from "./lib/format"
import { theme, THEMES, type Theme } from "./lib/preferences"
import { useRoute } from "./lib/router"
import { useStore } from "./lib/store"
import { Button, Link, SelectField } from "./ui/controls"
import { Dialog } from "./ui/dialog"
import { Status } from "./ui/status"
import { announce, toast } from "./ui/toast"

type Name = keyof typeof en.nav

const NAVIGATION: { group: Name; items: { id: string; name: Name }[] }[] = [
  { group: "watch", items: [
    { id: "", name: "overview" },
    { id: "requests", name: "requests" },
    { id: "usage", name: "usage" },
    { id: "billing", name: "billing" },
  ] },
  { group: "route", items: [
    { id: "providers", name: "providers" },
    { id: "credentials", name: "credentials" },
    { id: "channels", name: "channels" },
    { id: "configuration", name: "configuration" },
  ] },
  { group: "access", items: [
    { id: "keys", name: "keys" },
    { id: "organizations", name: "organizations" },
  ] },
]

/** Always reachable by thumb on a phone. The rest is behind "More". */
const TABS: { id: string; name: Name; icon: LucideIcon }[] = [
  { id: "", name: "overview", icon: Waypoints },
  { id: "requests", name: "requests", icon: Activity },
  { id: "usage", name: "usage", icon: ChartColumn },
  { id: "providers", name: "providers", icon: Route },
]

export function Shell({ children }: { children: ReactNode }) {
  const { t } = useTranslation()
  const { parts: [page = ""] } = useRoute()
  const [dialog, setDialog] = useState<"menu" | "account" | null>(null)
  const current = (id: string) => (page === id ? "page" as const : undefined)
  return (
    <div className="shell">
      <a className="skip" href="#main" onClick={(event) => {
        event.preventDefault()
        document.getElementById("main")?.focus()
      }}>{t("nav.skip")}</a>
      <nav className="side" aria-label={t("nav.label")}>
        <Link to="/" className="brand">gpmux</Link>
        <Groups page={page} />
        <button type="button" className="account" aria-haspopup="dialog" onClick={() => setDialog("account")}>
          {t("account.title")}
        </button>
      </nav>
      <div className="content">
        <SessionNotice />
        <main id="main" tabIndex={-1}>{children}</main>
        <DraftBar />
      </div>
      <nav className="bottom" aria-label={t("nav.label")}>
        <ul>
          {TABS.map(({ id, name, icon: Icon }) => (
            <li key={id}>
              <Link to={`/${id}`} className="" aria-current={current(id)}><Icon size={18} aria-hidden /><span>{t(`nav.${name}`)}</span></Link>
            </li>
          ))}
          <li>
            <button type="button" aria-haspopup="dialog" aria-current={TABS.some(({ id }) => id === page) ? undefined : "true"}
              onClick={() => setDialog("menu")}>
              <MenuIcon size={18} aria-hidden /><span>{t("nav.more")}</span>
            </button>
          </li>
        </ul>
      </nav>
      {dialog === "menu" && (
        <Dialog title={t("nav.label")} onClose={() => setDialog(null)}
          footer={<Button onClick={() => setDialog("account")}>{t("account.title")}</Button>}>
          <nav className="menu-groups" aria-label={t("nav.label")}><Groups page={page} onNavigate={() => setDialog(null)} /></nav>
        </Dialog>
      )}
      {dialog === "account" && <AccountDialog onClose={() => setDialog(null)} />}
    </div>
  )
}

function Groups({ page, onNavigate }: { page: string; onNavigate?: () => void }) {
  const { t } = useTranslation()
  const id = useId()
  return NAVIGATION.map(({ group, items }) => (
    <div key={group}>
      <p id={`${id}${group}`}>{t(`nav.${group}`)}</p>
      <ul aria-labelledby={`${id}${group}`}>
        {items.map((item) => (
          <li key={item.id}>
            <Link to={`/${item.id}`} className="" aria-current={page === item.id ? "page" : undefined} onClick={onNavigate}>
              {t(`nav.${item.name}`)}
            </Link>
          </li>
        ))}
      </ul>
    </div>
  ))
}

function AccountDialog({ onClose }: { onClose: () => void }) {
  const { t, i18n } = useTranslation()
  const format = useFormat()
  const account = useAccount()
  const current = useStore(session)
  const chosen = useStore(theme)
  const unpublished = useStore(draft) !== null
  const leave = async () => {
    draft.set(null)
    try {
      await signOut()
    } catch {
      toast(t("account.signOutOffline"), "caution")
    }
  }
  return (
    <Dialog
      title={t("account.title")}
      onClose={onClose}
      footer={!hosted && <Button onClick={() => void leave()}>{t(unpublished ? "account.signOutDiscard" : "account.signOut")}</Button>}
    >
      <p>
        {account.data && t("account.signedInAs", { user: account.data.account.user_id })}{" "}
        {hosted ? t("account.hosted") : current && t("account.until", { time: format.minute(current.expires_at_ms) })}
      </p>
      <SelectField label={t("account.language")} value={i18n.language}
        options={Object.entries(LANGUAGES).map(([value, label]) => ({ value, label }))}
        onChange={(value) => void setLanguage(value as Language)} />
      <SelectField label={t("account.theme")} value={chosen}
        options={THEMES.map((value) => ({ value, label: t(`theme.${value}`) }))}
        onChange={(value) => theme.set(value as Theme)} />
    </Dialog>
  )
}

const WARNING_MS = 10 * 60_000

/** A session cannot be extended, so say when it is about to end. */
function SessionNotice() {
  const { t } = useTranslation()
  const format = useFormat()
  const current = useStore(session)
  const [near, setNear] = useState(false)
  const expiry = current?.expires_at_ms
  useEffect(() => {
    if (!expiry) return
    const timer = setTimeout(() => setNear(true), Math.max(0, expiry - WARNING_MS - Date.now()))
    return () => clearTimeout(timer)
  }, [expiry])
  return (
    <div role="status">
      {near && expiry && <p className="notice"><Status tone="caution">{t("account.ending", { time: format.minute(expiry) })}</Status></p>}
    </div>
  )
}

function DraftBar() {
  const { t } = useTranslation()
  const { parts: [page, sub] } = useRoute()
  const { changes, conflicts, discard } = useDraft()
  const shown = changes.length > 0 && !(page === "configuration" && sub === "review")
  const count = t("draft.changes", { count: changes.length })
  useEffect(() => {
    if (shown) announce(count)
  }, [shown, count])
  if (!shown) return null
  return (
    <aside className="draft-bar" aria-label={t("draft.label")}>
      <p>
        {count}
        {conflicts.length > 0 && <Status tone="caution">{t("draft.conflicts", { count: conflicts.length })}</Status>}
      </p>
      <Button variant="quiet" onClick={discard}>{t("draft.discard")}</Button>
      <Link to="/configuration/review" className="button primary">{t("draft.review")}</Link>
    </aside>
  )
}
