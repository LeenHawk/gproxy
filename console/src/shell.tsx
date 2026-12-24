import {
  Activity, Building2, CircleUser, GitCompareArrows, KeyRound, LayoutGrid, Menu as MenuIcon, Receipt, Route, Settings2,
  ShieldCheck, Waypoints, type LucideIcon,
} from "lucide-react"
import { useEffect, useState, type ReactNode } from "react"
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
import { toast } from "./ui/toast"

type Name = keyof typeof en.nav

const NAVIGATION: { group: Name; items: { id: string; name: Name; icon: LucideIcon }[] }[] = [
  { group: "watch", items: [
    { id: "", name: "overview", icon: Waypoints },
    { id: "requests", name: "requests", icon: Activity },
    { id: "usage", name: "usage", icon: LayoutGrid },
    { id: "billing", name: "billing", icon: Receipt },
  ] },
  { group: "route", items: [
    { id: "providers", name: "providers", icon: Route },
    { id: "credentials", name: "credentials", icon: ShieldCheck },
    { id: "channels", name: "channels", icon: GitCompareArrows },
    { id: "configuration", name: "configuration", icon: Settings2 },
  ] },
  { group: "access", items: [
    { id: "keys", name: "keys", icon: KeyRound },
    { id: "organizations", name: "organizations", icon: Building2 },
  ] },
]

/** Always reachable by thumb on a phone. The rest is behind "More". */
const PRIMARY = ["", "requests", "usage", "providers"]

export function Shell({ children }: { children: ReactNode }) {
  const { t } = useTranslation()
  const { parts: [page = ""] } = useRoute()
  const [dialog, setDialog] = useState<"menu" | "account" | null>(null)
  const items = NAVIGATION.flatMap((group) => group.items)
  const link = ({ id, name, icon: Icon }: (typeof items)[number]) => (
    <Link key={id} to={`/${id}`} className="" aria-current={page === id ? "page" : undefined} onClick={() => setDialog(null)}>
      <Icon size={18} aria-hidden /><span>{t(`nav.${name}`)}</span>
    </Link>
  )
  const groups = NAVIGATION.map(({ group, items }) => (
    <div key={group}><h2>{t(`nav.${group}`)}</h2>{items.map(link)}</div>
  ))
  return (
    <div className="shell">
      <a className="skip" href="#main" onClick={(event) => {
        event.preventDefault()
        document.getElementById("main")?.focus()
      }}>{t("nav.skip")}</a>
      <nav className="side" aria-label={t("nav.label")}>
        <Link to="/" className="brand">gpmux</Link>
        {groups}
        <button type="button" className="account" onClick={() => setDialog("account")}>
          <CircleUser size={18} aria-hidden /><span>{t("account.title")}</span>
        </button>
      </nav>
      <div className="content">
        <SessionNotice />
        <main id="main" tabIndex={-1}>{children}</main>
        <DraftBar />
      </div>
      <nav className="bottom" aria-label={t("nav.label")}>
        {items.filter((item) => PRIMARY.includes(item.id)).map(link)}
        <button type="button" aria-current={PRIMARY.includes(page) ? undefined : "page"} onClick={() => setDialog("menu")}>
          <MenuIcon size={18} aria-hidden /><span>{t("nav.more")}</span>
        </button>
      </nav>
      {dialog === "menu" && (
        <Dialog title={t("nav.label")} onClose={() => setDialog(null)}
          footer={<Button onClick={() => setDialog("account")}><CircleUser size={16} aria-hidden />{t("account.title")}</Button>}>
          <div className="menu-groups">{groups}</div>
        </Dialog>
      )}
      {dialog === "account" && <AccountDialog onClose={() => setDialog(null)} />}
    </div>
  )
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
  if (!near || !expiry) return null
  return <p className="notice"><Status tone="caution">{t("account.ending", { time: format.minute(expiry) })}</Status></p>
}

function DraftBar() {
  const { t } = useTranslation()
  const { parts: [page, sub] } = useRoute()
  const { changes, conflicts, discard } = useDraft()
  if (!changes.length || (page === "configuration" && sub === "review")) return null
  return (
    <aside className="draft-bar" aria-label={t("draft.label")}>
      <p>
        {t("draft.changes", { count: changes.length })}
        {conflicts.length > 0 && <Status tone="caution">{t("draft.conflicts", { count: conflicts.length })}</Status>}
      </p>
      <Button variant="quiet" onClick={discard}>{t("draft.discard")}</Button>
      <Link to="/configuration/review" className="button primary">{t("draft.review")}</Link>
    </aside>
  )
}
