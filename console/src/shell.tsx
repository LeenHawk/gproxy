import {
  Activity, ArrowUpCircle, AppWindow, Boxes, Building2, ChartColumn, CircleUserRound, KeyRound, LayoutDashboard,
  Menu as MenuIcon, Network, Plug, ReceiptText, Replace, ScrollText, Settings2, ShieldCheck, Split, Users, X, type LucideIcon,
} from "lucide-react"
import { Button as UiButton } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet"
import { useEffect, useId, useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call, session, signOut } from "./api/client"
import { useAccount } from "./api/queries"
import { useChangeCount } from "./ui/changes"
import { hosted } from "./api/transport"
import { Appearance } from "./ui/appearance"
import { InstanceFooter } from "./ui/instance-footer"
import type en from "./i18n/en.json"
import { draft, useDraft } from "./lib/draft"
import { useInstanceName } from "./lib/instance"
import { useFormat } from "./lib/format"
import { ownDraft } from "./lib/own-rules"
import { organization } from "./lib/preferences"
import { useRoute } from "./lib/router"
import { useStore } from "./lib/store"
import { Button, Link, TextField } from "./ui/controls"
import { Dialog, useSubmit } from "./ui/dialog"
import { ErrorText } from "./ui/states"
import { Status } from "./ui/status"
import { announce, toast } from "./ui/toast"

type Name = keyof typeof en.nav
type Entry = { id: string; name: Name; icon: LucideIcon }
type Group = { group: Name; items: Entry[] }

const home = { id: "", name: "overview", icon: LayoutDashboard } as const
const usage = { id: "usage", name: "usage", icon: ChartColumn } as const
const keys = { id: "keys", name: "keys", icon: KeyRound } as const
const requests = { id: "requests", name: "requests", icon: Activity } as const
const authorizations = { id: "authorizations", name: "authorizations", icon: AppWindow } as const
const own = { id: "organization", name: "organizations", icon: Building2 } as const
const navigation: Group[] = [
  { group: "watch", items: [home, requests,
    usage, { id: "billing", name: "billing", icon: ReceiptText }] },
  { group: "route", items: [{ id: "providers", name: "providers", icon: Network }, { id: "models", name: "models", icon: Boxes },
    { id: "routes", name: "routes", icon: Split }, { id: "rewrites", name: "rewrites", icon: Replace }, { id: "mcp", name: "mcp", icon: Plug }] },
  { group: "access", items: [
    { id: "users", name: "users", icon: Users }, keys,
    { id: "organizations", name: "organizations", icon: Building2 },
    { id: "access", name: "permissions", icon: ShieldCheck },
  ] },
  { group: "system", items: [{ id: "configuration", name: "configuration", icon: Settings2 }, { id: "update", name: "update", icon: ArrowUpCircle }, { id: "audit", name: "audit", icon: ScrollText }] },
]

function Brand({ onNavigate }: { onNavigate?: () => void }) {
  const name = useInstanceName()
  return <Link to="/" className="brand" onClick={onNavigate}><img src={`${import.meta.env.BASE_URL}icon.svg`} width="25" height="25" alt="" /><span title={name}>{name}</span></Link>
}

export function Shell({ children, personal = false }: { children: ReactNode; personal?: boolean }) {
  const press = useRef<{ x: number; y: number } | null>(null)
  const signed = useStore(session)
  const { t } = useTranslation()
  const { parts: [requested = ""] } = useRoute()
  const page = personal && !["keys", "usage", "requests", "authorizations", "organization"].includes(requested) ? "" : requested === "credentials" ? "providers" : requested
  const [dialog, setDialog] = useState<"menu" | "account" | null>(null)
  const administers = useAccount().data?.organizations.some(({ role }) => role === "owner" || role === "admin")
  const groups: Group[] = personal ? [{ group: "access", items: [home, keys, requests, usage, authorizations, ...(administers ? [own] : [])] }] : navigation
  const account = (
    <button type="button" className="account" aria-haspopup="dialog" onClick={() => setDialog("account")}>
      <CircleUserRound size={18} aria-hidden /><span>{signed?.user_id ?? t("account.title")}</span>
    </button>
  )
  return (
    <div className="shell"
      onMouseDownCapture={event => { press.current = { x: event.clientX, y: event.clientY } }}
      onClickCapture={event => {
        // Dragging across a short label can still fire a click on the same control.
        const start = press.current
        press.current = null
        if (!start || !event.detail || !(event.target instanceof Element)) return
        const control = event.target.closest("a, button, label, summary")
        if (!control || Math.hypot(event.clientX - start.x, event.clientY - start.y) < 5) return
        event.preventDefault()
        event.stopPropagation()
        const selection = window.getSelection()
        if (selection?.isCollapsed && control.textContent) selection.selectAllChildren(control)
      }}>
      <a className="skip" href="#main" onClick={(event) => {
        event.preventDefault()
        document.getElementById("main")?.focus()
      }}>{t("nav.skip")}</a>
      <nav className="side" aria-label={t("nav.label")}>
        <Brand />
        <Groups page={page} groups={groups} />
        <div className="side-foot">
          {account}
          <Appearance />
        </div>
      </nav>
      <div className="content">
        <div className="compact-bar">
          <Sheet open={dialog === "menu"} onOpenChange={open => setDialog(open ? "menu" : null)}>
            <SheetTrigger asChild>
              <UiButton size="icon" variant="ghost" aria-label={t("nav.label")}><MenuIcon aria-hidden /></UiButton>
            </SheetTrigger>
            <SheetContent side="left" className="menu-groups" showCloseButton={false} aria-describedby={undefined}
              onCloseAutoFocus={event => {
                if (document.activeElement?.tagName === "H1" || dialog === "account") event.preventDefault()
              }}>
              <div className="flex items-center justify-between">
                <SheetTitle className="sr-only">{t("nav.label")}</SheetTitle>
                <Brand onNavigate={() => setDialog(null)} />
                <SheetClose asChild>
                  <UiButton size="icon" variant="ghost" aria-label={t("action.close")}><X aria-hidden /></UiButton>
                </SheetClose>
              </div>
              <nav aria-label={t("nav.label")}>
                <Groups page={page} groups={groups} onNavigate={() => setDialog(null)} />
              </nav>
              {account}
            </SheetContent>
          </Sheet>
          <Brand />
          <Appearance />
        </div>
        <SessionNotice />
        <main id="main" tabIndex={-1}>{children}</main>
        <InstanceFooter />
        {!personal && <DraftBar />}
      </div>
      {dialog === "account" && <AccountDialog onClose={() => setDialog(null)} />}
    </div>
  )
}

function Groups({ page, groups, onNavigate }: { page: string; groups: Group[]; onNavigate?: () => void }) {
  const { t } = useTranslation()
  const id = useId()
  return groups.map(({ group, items }) => (
    <div key={group} className="nav-group">
      <span className="visually-hidden" id={`${id}${group}`}>{t(`nav.${group}`)}</span>
      <ul aria-labelledby={`${id}${group}`}>
        {items.map(({ id: key, name, icon: Icon }) => (
          <li key={key}>
            <Link to={`/${key}`} className="nav-item" aria-current={page === key ? "page" : undefined} onClick={onNavigate}>
              <Icon size={17} aria-hidden />{t(`nav.${name}`)}
            </Link>
          </li>
        ))}
      </ul>
    </div>
  ))
}

function AccountDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const format = useFormat()
  const account = useAccount()
  const current = useStore(session)
  const [changing, setChanging] = useState(false)
  const platform = useStore(draft) !== null
  const unpublished = useStore(ownDraft) !== null || platform
  const leave = async () => {
    draft.set(null)
    ownDraft.set(null)
    organization.set(null)
    try {
      await signOut()
    } catch {
      toast(t("account.signOutOffline"), "caution")
    }
  }
  if (changing) return <ChangePassword onClose={onClose} />
  return (
    <Dialog
      title={t("account.title")}
      onClose={onClose}
      footer={!hosted && <>
        <Button onClick={() => setChanging(true)}>{t("account.changePassword")}</Button>
        <Button onClick={() => void leave()}>{t(unpublished ? "account.signOutDiscard" : "account.signOut")}</Button>
      </>}
    >
      <p>
        {account.data && t("account.signedInAs", { user: account.data.account.user_id })}{" "}
        {hosted ? t("account.hosted") : current && t("account.until", { time: format.minute(current.expires_at_ms) })}
      </p>
      <p><Link to="/about" onClick={onClose}>{t("instance.about")}</Link></p>
      <p><Link to="/authorizations" onClick={onClose}>{t("nav.authorizations")}</Link></p>
    </Dialog>
  )
}

function ChangePassword({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const [current, setCurrent] = useState("")
  const [password, setPassword] = useState("")
  const { busy, error, submit } = useSubmit(() => call("PUT /operator/password", { body: { current, password } }), () => {
    toast(t("account.passwordChanged"))
    onClose()
  })
  const wrong = error instanceof ApiError && error.kind === "invalid" && error.field === "current"
  return (
    <Dialog title={t("account.changePassword")} onClose={onClose} onSubmit={() => void submit()} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
    </>}>
      <TextField required type="password" autoComplete="current-password" label={t("account.currentPassword")}
        error={wrong ? t("account.wrongPassword") : undefined} value={current} onChange={setCurrent} />
      <TextField required type="password" autoComplete="new-password" minLength={8} maxLength={1024} placeholder={t("users.minLength")}
        label={t("account.newPassword")} value={password} onChange={setPassword} />
      <p className="hint">{t("account.passwordHint")}</p>
      {!wrong && <ErrorText error={error} />}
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
  const count = t("draft.changes", { count: useChangeCount() })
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
