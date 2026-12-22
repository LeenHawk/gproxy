import { usePageTitle } from "@/lib/use-page-title"
//! The shell: one navigation, one header, and the page under it.
//!
//! The sidebar is built from [`sectionsFor`], which is built from the caller's
//! capabilities — that is the whole of v4's answer to v3's two surfaces. An
//! ordinary account sees the self-service section and nothing else; an
//! instance operator sees that section and the administrative groups, in the same
//! shell, without a second application being loaded.

import { ResizableColumns } from "@/components/resizable-columns"
import { toast } from "sonner"
import { useEffect, useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { ChevronRight, ChevronsUpDown, CircleUserRound, Languages, LogOut, Menu, Monitor, Moon, RotateCw, Sun } from "lucide-react"
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { INFO_KEY, instanceInfo } from "@/api/settings"
import { signOut } from "@/api/session"
import { RESTART_KEY, restartMode, restartService } from "@/api/restart"
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog"
import { inShell } from "@/lib/transport"
import { useConsoleContext } from "@/capability/session"
import { sectionsFor, type NavSection } from "@/capability/navigation"
import { InstanceFooter } from "@/components/instance-footer"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel,
  DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { Separator } from "@/components/ui/separator"
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { SUPPORTED_LANGS, setLanguage, type LangCode } from "@/i18n"
import { Link } from "@/components/link"
import { useRoute } from "@/lib/router"
import { useTheme } from "@/lib/theme-context"
import type { Theme } from "@/lib/theme-state"
import { cn } from "@/lib/utils"

function ThemeToggle() {
  const { t } = useTranslation()
  const { theme, setTheme } = useTheme()
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="icon-sm" aria-label={t("theme.label")} title={t(`theme.${theme}`)}>
          {theme === "system" ? <Monitor /> : theme === "dark" ? <Moon /> : <Sun />}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-40">
        <DropdownMenuRadioGroup value={theme} onValueChange={(value) => setTheme(value as Theme)}>
          <DropdownMenuRadioItem value="light"><Sun />{t("theme.light")}</DropdownMenuRadioItem>
          <DropdownMenuRadioItem value="dark"><Moon />{t("theme.dark")}</DropdownMenuRadioItem>
          <DropdownMenuRadioItem value="system"><Monitor />{t("theme.system")}</DropdownMenuRadioItem>
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/// Shown only where the host can restart itself: the route answers 404 on a
/// host without a restart service and 403 below instance scope.
function RestartButton() {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const mode = useQuery({ queryKey: RESTART_KEY, queryFn: restartMode, retry: false, staleTime: Infinity })
  const restart = useMutation({
    mutationFn: restartService,
    onSuccess: (value) => { toast.success(t("update.restarting", { restart: value.restart })) },
    onError: (error) => { toast.error(error instanceof Error ? error.message : String(error)) },
  })
  if (!mode.isSuccess || mode.data.restart === "none") return null
  return (
    <>
      <Button variant="ghost" size="icon-sm" aria-label={t("update.restart")} title={t("update.restart")} disabled={restart.isPending} onClick={() => setOpen(true)}>
        <RotateCw />
      </Button>
      <AlertDialog open={open} onOpenChange={setOpen}>
        <AlertDialogContent aria-describedby={undefined}>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("update.restartConfirm")}</AlertDialogTitle>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("actions.cancel")}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => { setOpen(false); restart.mutate() }}>{t("update.restart")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}

function LanguageMenu() {
  const { t, i18n } = useTranslation()
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="sm"><Languages data-icon="inline-start" />{t(`language.${i18n.language as LangCode}`)}</Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuRadioGroup value={i18n.language} onValueChange={(value) => void setLanguage(value as LangCode)}>
          {SUPPORTED_LANGS.map((code) => (
            <DropdownMenuRadioItem key={code} value={code}>{t(`language.${code}`)}</DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

function AccountMenu() {
  const { t } = useTranslation()
  const context = useConsoleContext()
  const client = useQueryClient()
  // Reset rather than clear: clearing empties the cache but leaves the
  // mounted session query holding its last answer, which keeps the shell on
  // screen after the cookie is already gone. Resetting drops every cached
  // answer *and* re-asks for the session, which is what renders the sign-in
  // page. `onSettled` rather than `onSuccess`, because a sign-out whose
  // request failed still has to end the session on this side.
  const busy = useIsMutating() > 0
  const end = useMutation({ mutationFn: signOut, onSettled: () => client.resetQueries() })
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" className="h-auto min-h-8 w-full justify-start gap-3 py-2">
          <CircleUserRound data-icon="inline-start" />
          <span className="min-w-0 flex-1 whitespace-normal wrap-anywhere text-left">{context.userName}</span>
          <ChevronsUpDown data-icon="inline-end" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent side="top" align="start" className="w-56">
        <DropdownMenuLabel className="font-normal">
          <span className="block truncate text-sm">{context.userName}</span>
          <span className="block text-xs text-muted-foreground">{t(`scope.${context.scope?.kind ?? "none"}`)}</span>
        </DropdownMenuLabel>
        {inShell && context.scopes.length <= 1 ? null : <DropdownMenuSeparator />}
        {context.scopes.length > 1 ? <DropdownMenuRadioGroup value={context.scope?.selector ?? ""} onValueChange={value => { void context.switchScope?.(value).catch(error => { toast.error(String(error)) }) }}>
          {context.scopes.map(scope => <DropdownMenuRadioItem key={scope.selector} value={scope.selector} disabled={busy}>{scope.name ?? t(`scope.${scope.kind}`)}</DropdownMenuRadioItem>)}
        </DropdownMenuRadioGroup> : null}
        {/* The window is the local administrator; there is no session to end. */}
        {inShell ? null : <DropdownMenuGroup>
          <DropdownMenuItem disabled={end.isPending} onSelect={() => end.mutate()}>
            <LogOut /> {t("actions.signOut")}
          </DropdownMenuItem>
        </DropdownMenuGroup>}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

function Brand({ onNavigate }: { onNavigate?: () => void }) {
  const info = useQuery({ queryKey: INFO_KEY, queryFn: instanceInfo })
  const name = info.data?.instanceName === "default" ? "GPROXY" : info.data?.instanceName ?? "GPROXY"
  return (
    <Link to="/" onClick={onNavigate} className="flex shrink-0 items-center gap-2.5 font-semibold tracking-tight">
      <img src={`${import.meta.env.BASE_URL}favicon-96x96.png`} alt="" className="size-9" />
      <span className="max-w-36 truncate" title={name}>{name}</span>
    </Link>
  )
}

function Navigation({ sections, route, onNavigate }: {
  sections: Array<NavSection>
  route: string
  onNavigate?: () => void
}) {
  const { t } = useTranslation()
  return (
    <nav className="flex flex-col gap-3" aria-label={t("shell.navigation")}>
      {sections.map((section) => {
        const current = section.items.some((item) => item.route === route)
        const SectionIcon = section.icon
        if (section.standalone || section.id === "rules") return <Link key={section.id} to={section.items[0].route} onClick={onNavigate} aria-current={current ? "page" : undefined} className={cn("flex items-center gap-3 rounded-lg px-3 py-2.5 text-sm font-medium hover:bg-sidebar-accent/60", current ? "bg-sidebar-accent text-sidebar-foreground" : "text-muted-foreground")}><SectionIcon className="size-4.5 shrink-0" aria-hidden /><span className="min-w-0 wrap-anywhere">{t(`nav.${section.items[0].id}`)}</span></Link>
        return (
          <details key={section.id} open={current} className="group/section">
            <summary className={cn(
              "flex cursor-pointer list-none items-center gap-3 rounded-lg px-3 py-2.5 text-sm font-medium outline-none transition-colors hover:bg-sidebar-accent/60 focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden",
              current ? "text-sidebar-foreground" : "text-muted-foreground",
            )}>
              <SectionIcon className="size-4.5 shrink-0" strokeWidth={1.75} aria-hidden="true" />
              <span className="min-w-0 flex-1 wrap-anywhere">{t(`section.${section.id}`)}</span>
              <ChevronRight className="size-3.5 shrink-0 transition-transform group-open/section:rotate-90 motion-reduce:transition-none" aria-hidden="true" />
            </summary>
            <ul className="mt-1 ml-5 flex flex-col gap-1 border-l border-sidebar-border pb-1 pl-3">
              {section.items.map((item) => {
                const Icon = item.icon
                const active = route === item.route
                return (
                  <li key={item.id}>
                    <Link
                      to={item.route}
                      onClick={onNavigate}
                      aria-current={active ? "page" : undefined}
                      className={cn(
                        "flex min-h-9 items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring",
                        active
                          ? "bg-sidebar-accent font-medium text-sidebar-primary"
                          : "text-muted-foreground hover:bg-sidebar-accent/60 hover:text-sidebar-foreground",
                      )}
                    >
                      <Icon className="size-4 shrink-0" strokeWidth={1.75} aria-hidden="true" />
                      <span className="min-w-0 whitespace-normal wrap-anywhere">{item.label ?? t(`nav.${item.id}`)}</span>
                    </Link>
                  </li>
                )
              })}
            </ul>
          </details>
        )
      })}
    </nav>
  )
}

type NavigationMode = "personal" | "admin"

function Sidebar({ sections, route, mode, onModeChange, onNavigate }: {
  sections: Array<NavSection>
  route: string
  mode: NavigationMode
  onModeChange: (mode: NavigationMode) => void
  onNavigate?: () => void
}) {
  const { t } = useTranslation()
  const info = useQuery({ queryKey: INFO_KEY, queryFn: instanceInfo })
  const personal = sections.filter(section => section.id === "self").flatMap(section =>
    section.items.map(item => ({ id: item.id, icon: item.icon, items: [item], standalone: true })),
  )
  const admin = sections.filter(section => section.id !== "self" && section.id !== "about")
  const shared = sections.filter(section => section.id === "about")
  return (
    <div className="flex h-full min-h-0 flex-col bg-sidebar text-sidebar-foreground">
      <div className="flex h-16 shrink-0 items-center px-5"><Brand onNavigate={onNavigate} /></div>
      <Separator />
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto overscroll-contain px-3 py-4">
        {admin.length ? <Tabs value={mode} onValueChange={value => onModeChange(value as NavigationMode)} className="gap-4">
          <TabsList variant="slider" className="w-full" aria-label={t("shell.navigation")}>
            <span aria-hidden="true" className={cn(
              "pointer-events-none absolute inset-y-[3px] left-[3px] -z-10 w-[calc((100%-6px)/2)] rounded-md bg-background shadow-sm transition-transform duration-200 ease-out motion-reduce:transition-none",
              mode === "admin" && "translate-x-full",
            )} />
            <TabsTrigger value="personal">{t("shell.personal")}</TabsTrigger>
            <TabsTrigger value="admin">{t("shell.admin")}</TabsTrigger>
          </TabsList>
          <TabsContent value="personal"><Navigation sections={personal} route={route} onNavigate={onNavigate} /></TabsContent>
          <TabsContent value="admin"><Navigation sections={admin} route={route} onNavigate={onNavigate} /></TabsContent>
        </Tabs> : <Navigation sections={personal} route={route} onNavigate={onNavigate} />}
        <Navigation sections={shared} route={route} onNavigate={onNavigate} />
      </div>
      <Separator />
      <div className="shrink-0 p-3">
        <AccountMenu />
        {info.data ? <div className="mt-2 flex justify-between px-3 text-xs text-muted-foreground"><span>v{info.data.version}</span><code title={info.data.hash}>{info.data.hash.slice(0, 9)}</code></div> : null}
      </div>
    </div>
  )
}

export function AppShell({ children }: { children: ReactNode }) {
  const { t } = useTranslation()
  const context = useConsoleContext()
  const route = useRoute()
  const navRoute = route.startsWith("/providers/") ? "/providers" : route === "/settings/transfer" ? "/settings" : route
  const sections = sectionsFor(context)
  const section = sections.find((group) => group.items.some((item) => item.route === navRoute))
  const item = section?.items.find((item) => item.route === navRoute)
  const routeMode = section && section.id !== "about" ? section.id === "self" ? "personal" : "admin" : null
  const [navigation, setNavigation] = useState<{ route: string; mode: NavigationMode }>(() => ({ route: navRoute, mode: routeMode ?? "personal" }))
  if (navigation.route !== navRoute) {
    setNavigation({ route: navRoute, mode: routeMode ?? navigation.mode })
  }
  const setNavigationMode = (mode: NavigationMode) => setNavigation({ route: navRoute, mode })
  const info = useQuery({ queryKey: INFO_KEY, queryFn: instanceInfo })
  usePageTitle(item ? t(`nav.${item.id}`) : t("shell.mainContent"), info.data?.instanceName === "default" ? "GPROXY" : info.data?.instanceName ?? "GPROXY")
  const ActiveIcon = item?.icon
  const [open, setOpen] = useState(false)
  const mainRef = useRef<HTMLElement>(null)
  const previousRoute = useRef(route)
  const drawerRoute = useRef(route)

  useEffect(() => {
    if (previousRoute.current === route) return
    previousRoute.current = route
    const frame = requestAnimationFrame(() => mainRef.current?.focus({ preventScroll: true }))
    return () => cancelAnimationFrame(frame)
  }, [route])

  return (
    <>
    <a href="#console-main" className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-40 focus:rounded-lg focus:bg-background focus:px-4 focus:py-3 focus:text-foreground" onClick={event => { event.preventDefault(); mainRef.current?.focus() }}>{t("shell.skipToContent")}</a>
    <ResizableColumns storageKey="gproxy.layout.navigation.v1" initialWidth={248} minWidth={192} maxWidth={400} contentMinWidth={640} label={t("shell.navigation")} handleClassName="sticky top-0 h-dvh" className="min-h-dvh bg-background text-foreground">
      <aside className="sticky top-0 hidden h-dvh lg:block">
        <Sidebar sections={sections} route={navRoute} mode={navigation.mode} onModeChange={setNavigationMode} />
      </aside>
      <div className="flex min-w-0 flex-col">
        <header className="top-0 z-30 flex min-h-16 flex-wrap items-center gap-2 border-b border-border bg-background/95 px-4 py-2 backdrop-blur lg:sticky lg:px-8">
          <Sheet open={open} onOpenChange={next => { if (next) drawerRoute.current = route; setOpen(next) }}>
            <SheetTrigger asChild>
              <Button variant="ghost" size="icon" className="lg:hidden" aria-label={t("shell.navigation")}>
                <Menu />
              </Button>
            </SheetTrigger>
            <SheetContent side="left" onCloseAutoFocus={event => {
              if (drawerRoute.current !== route) { event.preventDefault(); mainRef.current?.focus({ preventScroll: true }) }
            }} closeLabel={t("actions.close")} aria-describedby={undefined} className="gap-0 data-[side=left]:w-72 data-[side=left]:sm:max-w-72">
              <SheetTitle className="sr-only">{t("shell.navigation")}</SheetTitle>
              <Sidebar sections={sections} route={navRoute} mode={navigation.mode} onModeChange={setNavigationMode} onNavigate={() => setOpen(false)} />
            </SheetContent>
          </Sheet>
          <div className="min-w-0 flex-1 lg:hidden"><Brand /></div>
          {section && item && ActiveIcon ? (
            <div className="hidden min-w-0 items-center gap-2.5 text-sm lg:flex">
              {!section.standalone ? <><span className="text-muted-foreground">{t(`section.${section.id}`)}</span>
              <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden="true" /></> : null}
              <ActiveIcon className="size-4 shrink-0" strokeWidth={1.75} aria-hidden="true" />
              <span className="truncate font-medium">{item.label ?? t(`nav.${item.id}`)}</span>
            </div>
          ) : null}
          <div className="ml-auto flex shrink-0 items-center gap-1">
            {sections.some((group) => group.items.some((entry) => entry.id === "update")) ? <RestartButton /> : null}
            <LanguageMenu />
            <ThemeToggle />
          </div>
        </header>
        <main id="console-main" ref={mainRef} tabIndex={-1} aria-label={t("shell.mainContent")} className="scroll-mt-20 mx-auto w-full min-w-0 max-w-[1400px] flex-1 px-4 py-6 lg:px-8">
          {!context.scope && context.scopes.length ? <div className="mb-6 flex flex-col gap-2"><p>{t("management.chooseScope")}</p><Select onValueChange={value => { void context.switchScope?.(value).catch(error => toast.error(String(error))) }}><SelectTrigger aria-label={t("management.chooseScope")}><SelectValue placeholder={t("management.chooseScope")} /></SelectTrigger><SelectContent><SelectGroup>{context.scopes.map(scope => <SelectItem key={scope.selector} value={scope.selector}>{scope.name ?? t(`scope.${scope.kind}`)}</SelectItem>)}</SelectGroup></SelectContent></Select></div> : null}
          {children}
        </main>
        <InstanceFooter />
      </div>
    </ResizableColumns>
    </>
  )
}
