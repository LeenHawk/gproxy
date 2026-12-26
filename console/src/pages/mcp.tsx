import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Activity, Plus } from "lucide-react"
import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { ConfigDocument, McpCredential, McpServer, McpSignInStarted, McpStoredCredential, McpTool, ToolNature } from "@/api/types"
import { hosted } from "@/api/transport"
import { ToolNatureValues } from "@/api/types"
import { Button as ButtonShape } from "@/components/ui/button"
import { equal } from "@/lib/document"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { navigate, to } from "@/lib/router"
import { SetupNetwork } from "@/network"
import { Button, CopyButton, Field, Link, Menu, TextField, Toggle, type MenuItem } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { FieldSet, PairEntries, RadioEntries, SecretField } from "@/ui/entries"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"

const Access = lazy(() => import("@/policies").then(({ McpServerAccess }) => ({ default: McpServerAccess })))

const ID = "[A-Za-z0-9_\\-]{1,32}"
const endpoint = (id?: string) => `${hosted ? "" : window.location.origin}/connect/mcp${id ? `/${id}` : ""}`
const nameOf = (credential: McpCredential) => credential.label || credential.id

const editServer = (edit: Edit, id: string, change: (server: McpServer) => McpServer) =>
  edit((document) => ({ ...document, mcp_servers: document.mcp_servers.map((server) => (server.id === id ? change(server) : server)) }))

function without<T>(entries: Record<string, T>, ids: string[]): Record<string, T> {
  return Object.fromEntries(Object.entries(entries).filter(([id]) => !ids.includes(id)))
}

/** What the configuration says about credentials apart from their server. */
function forget(document: ConfigDocument, credentials: string[], servers: string[] = []): ConfigDocument {
  const { accounting } = document
  const { rules } = accounting
  return {
    ...document,
    accounting: {
      ...accounting,
      credentials: without(accounting.credentials, credentials),
      rules: {
        ...rules,
        visibility: {
          ...rules.visibility,
          credentials: without(rules.visibility.credentials, credentials),
          providers: without(rules.visibility.providers, servers),
        },
      },
    },
  }
}

function useStored(ids: string[]) {
  return useQuery({
    queryKey: ["mcp-credentials", ids],
    queryFn: ({ signal }) => call("GET /operator/mcp/credentials", { query: { ids: ids.join(",") }, signal }),
    enabled: ids.length > 0,
  })
}

function Address({ id }: { id?: string }) {
  const { t } = useTranslation()
  return (
    <div className="flex flex-wrap items-center gap-2">
      <code className="[overflow-wrap:anywhere]">{endpoint(id)}</code>
      <CopyButton value={endpoint(id)} label={t("copy.action")} />
    </div>
  )
}

export function McpPage() {
  const { t } = useTranslation()
  const { config, document, base, edit, readOnly } = useDraft()
  const [adding, setAdding] = useState(false)
  const servers = document?.mcp_servers ?? []
  const before = new Map(base?.value.mcp_servers.map((server) => [server.id, server]))
  const adder = <Button variant="primary" disabled={readOnly} onClick={() => setAdding(true)}><Plus size={16} aria-hidden data-icon="inline-start" />{t("mcp.add")}</Button>
  const columns: Column<McpServer>[] = [
    {
      id: "name", label: t("mcp.server"), primary: true, sort: (server) => server.name || server.id,
      cell: (server) => (
        <div className="py-1">
          <Link className="font-medium text-foreground no-underline hover:underline" to={to("mcp", server.id)}>{server.name || server.id}</Link>
          {!equal(server, before.get(server.id)) && <em className="edited">{t(before.has(server.id) ? "draft.edited" : "draft.new")}</em>}
          <div className="text-[13px] font-normal text-muted-foreground"><code className="[overflow-wrap:anywhere]">{server.url.replace(/^https:\/\//, "")}</code></div>
        </div>
      ),
    },
    {
      id: "state", label: t("providers.state"), aside: true, sort: (server) => Number(server.enabled),
      cell: (server) => <Status tone={server.enabled ? "clear" : "idle"}>{t(server.enabled ? "state.enabled" : "state.disabled")}</Status>,
    },
    { id: "id", label: t("mcp.id"), sort: (server) => server.id, cell: (server) => <code>{server.id}</code> },
    {
      id: "credentials", label: t("nav.credentials"), numeric: true, sort: (server) => server.credentials.length,
      cell: (server) => server.credentials.length || <Status tone="caution">{t("mcp.unusable")}</Status>,
    },
    {
      id: "who", label: t("mcp.who"),
      cell: (server) => t(document && Object.hasOwn(document.accounting.rules.visibility.providers, server.id) ? "mcp.some" : "mcp.everyone"),
    },
  ]
  return (
    <Page title={t("nav.mcp")} note={t("mcp.note")} tools={servers.length > 0 && adder}>
      {!document ? <Loaded result={config} permission="view_configuration" rows={6}>{() => null}</Loaded>
        : !servers.length ? <Empty title={t("mcp.none")} action={adder}>{t("mcp.noneNote")}</Empty>
          : <>
              <Section title={t("mcp.connect")} note={t("mcp.connectNote")}><Address /></Section>
              <Table opens label={t("nav.mcp")} columns={columns} rows={servers} rowKey={(server) => server.id} />
            </>}
      {adding && document && <AddServer document={document} edit={edit} onClose={() => setAdding(false)} />}
    </Page>
  )
}

function urlProblem(url: string): boolean {
  try {
    const { protocol, hostname } = new URL(url)
    return protocol !== "https:" && !(protocol === "http:" && /^(localhost|127\.[\d.]+|\[::1\])$/.test(hostname))
  } catch {
    return true
  }
}

function AddServer({ document, edit, onClose }: { document: ConfigDocument; edit: Edit; onClose: () => void }) {
  const { t } = useTranslation()
  const [id, setId] = useState("")
  const [name, setName] = useState("")
  const [url, setUrl] = useState("")
  const [checked, setChecked] = useState(false)
  const taken = [...document.providers, ...document.mcp_servers].some((item) => item.id === id)
  const idError = taken ? t("mcp.idTaken") : checked && !new RegExp(`^${ID}$`).test(id) ? t("mcp.idWrong") : undefined
  const urlError = checked && urlProblem(url) ? t("mcp.urlWrong") : undefined
  const save = () => {
    setChecked(true)
    if (taken || !new RegExp(`^${ID}$`).test(id) || urlProblem(url)) return
    edit((current) => ({
      ...current, mcp_servers: [...current.mcp_servers, { id, name: name.trim(), enabled: true, url: url.trim(), credentials: [], tools: {} }],
    }))
    navigate(to("mcp", id))
  }
  return (
    <Dialog title={t("mcp.add")} onClose={onClose} onSubmit={save} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary">{t("mcp.add")}</Button>
    </>}>
      <TextField code label={t("mcp.url")} hint={t("mcp.urlHint")} error={urlError} placeholder="https://mcp.example.com/mcp" value={url} onChange={(next) => setUrl(next.trim())} />
      <TextField code label={t("mcp.id")} hint={t("mcp.idHint")} error={idError} value={id} onChange={(next) => setId(next.trim())} />
      <TextField label={t("mcp.name")} hint={t("mcp.nameHint")} value={name} onChange={setName} />
    </Dialog>
  )
}

export function McpServerPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const [removing, setRemoving] = useState(false)
  const server = document?.mcp_servers.find((item) => item.id === id)
  const name = server?.name || id
  const change = (next: Partial<McpServer>) => editServer(edit, id, (current) => ({ ...current, ...next }))
  const remove = async () => {
    edit((current) => forget(
      { ...current, mcp_servers: current.mcp_servers.filter((item) => item.id !== id) },
      server?.credentials.map((credential) => credential.id) ?? [], [id]))
    navigate("/mcp")
  }
  return (
    <Page title={name} back={{ to: "/mcp", label: t("nav.mcp") }} note={server && <code className="[overflow-wrap:anywhere]">{server.url}</code>}
      tools={server && <>
        <Toggle label={t("provider.enabled")} checked={server.enabled} disabled={readOnly} onChange={(enabled) => change({ enabled })} />
        <ButtonShape asChild variant="outline">
          <Link to={`/requests?provider=${encodeURIComponent(id)}`}><Activity aria-hidden data-icon="inline-start" />{t("mcp.calls")}</Link>
        </ButtonShape>
        <Menu label={t("provider.actions")} items={[{ label: t("mcp.remove"), danger: true, disabled: readOnly, onSelect: () => setRemoving(true) }]} />
      </>}>
      {!document ? <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
        : !server ? <Empty title={t("mcp.missing")}><Link to="/mcp">{t("nav.mcp")}</Link></Empty>
          : <Body document={document} edit={edit} readOnly={readOnly} server={server} change={change} />}
      {removing && (
        <Confirm danger title={t("mcp.removeTitle", { name })} action={t("mcp.remove")} run={remove} onClose={() => setRemoving(false)}>
          <p>{t("mcp.removeBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}

interface PartProps {
  document: ConfigDocument
  edit: Edit
  readOnly: boolean
  server: McpServer
  change: (next: Partial<McpServer>) => void
}

function Body(props: PartProps) {
  const { t } = useTranslation()
  const { document, edit, readOnly, server, change } = props
  const ids = server.credentials.map((credential) => credential.id)
  const tools = useQuery({
    queryKey: ["mcp-tools", server.url, server.network ?? null, ids],
    queryFn: ({ signal }) => call("POST /operator/mcp/tools", { body: { server }, signal }),
    enabled: ids.length > 0 && !urlProblem(server.url),
    staleTime: Infinity,
    retry: false,
  })
  return (
    <div className="grid gap-10">
      <Section title={t("provider.settings")}>
        <fieldset className="plain" disabled={readOnly}>
          <div className="form-grid">
            <TextField code label={t("mcp.url")} hint={t("mcp.urlHint")} error={urlProblem(server.url) ? t("mcp.urlWrong") : undefined}
              value={server.url} onChange={(url) => change({ url: url.trim() })} />
            <TextField label={t("mcp.name")} value={server.name} onChange={(name) => change({ name })} />
            <SetupNetwork value={server.network} onChange={(network) => editServer(edit, server.id, ({ network: _, ...current }) =>
              (network.profile ? { ...current, network } : current))} />
          </div>
        </fieldset>
      </Section>
      <Credentials {...props} />
      <Tools {...props} result={tools} />
      <Suspense fallback={<Loading rows={4} />}>
        <Access document={document} edit={edit} readOnly={readOnly} server={server} tools={tools.data?.map((tool) => tool.name) ?? Object.keys(server.tools)} />
      </Suspense>
      <Section title={t("mcp.connect")} note={t("mcp.connectOne")}><Address id={server.id} /></Section>
    </div>
  )
}

const NO_POLICY = { disabled: false, allow_paid_usage: false, max_used: {} }

function Credentials({ document, edit, readOnly, server, change }: PartProps) {
  const { t } = useTranslation()
  const { credentials } = server
  const stored = useStored(credentials.map((credential) => credential.id))
  const [dialog, setDialog] = useState<McpCredential | "new" | null>(null)
  const [removing, setRemoving] = useState<McpCredential | null>(null)
  const policies = document.accounting.credentials
  const disabled = (id: string) => Object.hasOwn(policies, id) && !!policies[id]?.disabled
  const move = (index: number, by: number) => {
    const next = [...credentials]
    next.splice(index + by, 0, ...next.splice(index, 1))
    change({ credentials: next })
  }
  const items = (credential: McpCredential): MenuItem[] => {
    const index = credentials.indexOf(credential)
    return [
      { label: t("mcp.replace"), onSelect: () => setDialog(credential) },
      { label: t("mcp.earlier"), disabled: index === 0, onSelect: () => move(index, -1) },
      { label: t("mcp.later"), disabled: index === credentials.length - 1, onSelect: () => move(index, 1) },
      {
        label: t(disabled(credential.id) ? "mcp.enable" : "mcp.disable"),
        onSelect: () => edit((current) => ({
          ...current,
          accounting: {
            ...current.accounting,
            credentials: {
              ...current.accounting.credentials,
              [credential.id]: { ...NO_POLICY, ...current.accounting.credentials[credential.id], disabled: !disabled(credential.id) },
            },
          },
        })),
      },
      { label: t("mcp.removeCredential"), danger: true, onSelect: () => setRemoving(credential) },
    ]
  }
  const columns: Column<McpCredential>[] = [
    { id: "name", label: t("mcp.credential"), primary: true, cell: (credential) => <>{nameOf(credential)}{credential.label && <div className="text-[13px] font-normal text-muted-foreground"><code>{credential.id}</code></div>}</> },
    { id: "kind", label: t("mcp.kind"), cell: (credential) => <Kind stored={stored.data?.find((item) => item.id === credential.id)} /> },
    {
      id: "state", label: t("providers.state"), aside: true,
      cell: (credential) => <State loaded={!!stored.data} disabled={disabled(credential.id)} stored={stored.data?.find((item) => item.id === credential.id)} />,
    },
    ...(readOnly ? [] : [{
      id: "actions", label: t("table.actions"), aside: true,
      cell: (credential: McpCredential) => <Menu label={t("mcp.actionsFor", { name: nameOf(credential) })} items={items(credential)} />,
    }]),
  ]
  return (
    <Section title={t("nav.credentials")} note={t("mcp.credentialsNote")} tools={
      <Button disabled={readOnly || urlProblem(server.url)} onClick={() => setDialog("new")}><Plus size={14} aria-hidden />{t("mcp.addCredential")}</Button>
    }>
      {credentials.length ? <Table label={t("nav.credentials")} columns={columns} rows={credentials} rowKey={(credential) => credential.id} />
        : <p className="hint">{t("mcp.noCredentials")}</p>}
      <ErrorText error={stored.error} />
      {dialog && <CredentialDialog server={server} current={dialog === "new" ? undefined : dialog} onClose={() => setDialog(null)}
        onSaved={(credential) => editServer(edit, server.id, (current) => ({
          ...current,
          credentials: current.credentials.some((item) => item.id === credential.id)
            ? current.credentials.map((item) => (item.id === credential.id ? credential : item)) : [...current.credentials, credential],
        }))} />}
      {removing && (
        <Confirm danger title={t("mcp.removeTitle", { name: nameOf(removing) })} action={t("mcp.removeCredential")} onClose={() => setRemoving(null)}
          run={async () => edit((current) => forget({
            ...current,
            mcp_servers: current.mcp_servers.map((item) => (item.id === server.id
              ? { ...item, credentials: item.credentials.filter((credential) => credential.id !== removing.id) } : item)),
          }, [removing.id]))}>
          <p>{t("mcp.removeCredentialBody")}</p>
        </Confirm>
      )}
    </Section>
  )
}

function Kind({ stored }: { stored?: McpStoredCredential }) {
  const { t } = useTranslation()
  if (!stored) return "–"
  return <>{t(`mcp.kind_${stored.kind}`)}{stored.headers.length > 0 && <div className="text-[13px] text-muted-foreground">{t("mcp.withHeaders", { names: stored.headers.join(", ") })}</div>}</>
}

function State({ stored, loaded, disabled }: { stored?: McpStoredCredential; loaded: boolean; disabled: boolean }) {
  const { t } = useTranslation()
  const format = useFormat()
  if (disabled) return <Status tone="idle">{t("state.disabled")}</Status>
  if (!loaded) return null
  if (!stored) return <Status tone="fault">{t("mcp.lost")}</Status>
  if (stored.invalid) return <Status tone="fault">{t("mcp.refused", { reason: stored.invalid })}</Status>
  if (stored.expires_at_ms) return <Status tone="caution">{t("mcp.expires", { time: format.relative(stored.expires_at_ms) })}</Status>
  return <Status tone="clear">{t("mcp.stored")}</Status>
}

interface DialogProps {
  server: McpServer
  /** Replaces its secret instead of adding one. */
  current?: McpCredential
  onSaved: (credential: McpCredential) => void
  onClose: () => void
}

function CredentialDialog({ server, current, onSaved, onClose }: DialogProps) {
  const { t } = useTranslation()
  const client = useQueryClient()
  const [kind, setKind] = useState("sign_in")
  const [label, setLabel] = useState(current?.label ?? "")
  const [key, setKey] = useState("")
  const [headers, setHeaders] = useState<Record<string, string>>({})
  const [started, setStarted] = useState<McpSignInStarted | null>(null)
  const title = current ? t("mcp.replaceTitle", { name: nameOf(current) }) : t("mcp.addCredential")
  const saved = ({ id }: { id: string }) => {
    onSaved({ id, label: label.trim() })
    for (const name of ["mcp-credentials", "mcp-tools"]) void client.invalidateQueries({ queryKey: [name] })
    onClose()
  }
  const { busy, error, submit } = useSubmit(async () => {
    if (kind === "sign_in") setStarted(await call("POST /operator/mcp/sign-in", { body: { server } }))
    else saved(await call("POST /operator/mcp/credentials", { body: { url: server.url, id: current?.id, key: kind === "key" ? key : null, headers } }))
  }, () => {})
  if (started) return <SignIn title={title} started={started} replaces={current?.id} onDone={saved} onClose={onClose} />
  return (
    <Dialog title={title} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t(kind === "sign_in" ? "login.continue" : "action.save")}</Button>
    </>}>
      <TextField label={t("mcp.label")} value={label} onChange={setLabel} />
      <RadioEntries label={t("mcp.kind")} value={kind} onChange={setKind}
        options={(["sign_in", "key", "none"] as const).map((value) => ({ value, label: t(`mcp.kind_${value}`), hint: t(`mcp.kindHint_${value}`) }))} />
      {kind === "key" && <SecretField required label={t("mcp.key")} hint={t("mcp.keyHint")} value={key} onChange={setKey} />}
      {kind !== "sign_in" && (
        <FieldSet label={t("mcp.headers")} hint={t("mcp.headersHint")}>
          <PairEntries secret label={t("mcp.headers")} names={[t("mcp.header"), t("mcp.value")]} value={headers} onChange={(next = {}) => setHeaders(next)} />
        </FieldSet>
      )}
      <ErrorText error={error} />
    </Dialog>
  )
}

function SignIn({ title, started, replaces, onDone, onClose }: {
  title: string
  started: McpSignInStarted
  replaces?: string
  onDone: (saved: { id: string }) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const [address, setAddress] = useState("")
  const { busy, error, submit } = useSubmit(async () => onDone(await call("POST /operator/mcp/sign-in/{session}", {
    path: { session: started.session }, body: { address: address.trim(), credential: replaces },
  })), () => {})
  return (
    <Dialog title={title} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("login.finish")}</Button>
    </>}>
      <ol className="steps">
        <li>
          <p>{t("mcp.openPage")}</p>
          <div className="actions">
            <a className="button outline" href={started.authorize_url} target="_blank" rel="noopener noreferrer">{t("login.openLink")}</a>
            <CopyButton value={started.authorize_url} label={t("login.copyLink")} />
          </div>
        </li>
        <li>
          <p>{t("mcp.approve")} <code className="wrap">http://127.0.0.1:47821/callback</code></p>
        </li>
        <li>
          <Field label={t("login.callback")} hint={t("login.callbackHint")}>
            {(field) => <textarea {...field} className="code" rows={3} required spellCheck={false} autoComplete="off" value={address} onChange={(event) => setAddress(event.target.value)} />}
          </Field>
        </li>
      </ol>
      <ErrorText error={error} />
    </Dialog>
  )
}

interface Row {
  name: string
  tool?: McpTool
}

function Tools({ readOnly, server, change, result }: PartProps & { result: ReturnType<typeof useQuery<McpTool[]>> }) {
  const { t } = useTranslation()
  const { isFetching, error, data } = result
  const listed = new Set(data?.map(({ name }) => name))
  const rows: Row[] = [
    ...(data ?? []).map((tool) => ({ name: tool.name, tool })),
    ...Object.keys(server.tools).filter((name) => !listed.has(name)).map((name) => ({ name })),
  ]
  const set = (name: string, nature: string) => {
    const others = without(server.tools, [name])
    change({ tools: nature ? { ...others, [name]: nature as ToolNature } : others })
  }
  const own = (name: string) => (Object.hasOwn(server.tools, name) ? server.tools[name] ?? "" : "")
  const columns: Column<Row>[] = [
    {
      id: "name", label: t("mcp.tool"), primary: true, sort: ({ name }) => name,
      cell: ({ name, tool }) => <div className="py-1">
        <code className="[overflow-wrap:anywhere]">{name}</code>
        {(tool?.description ?? tool?.title) && <p className="line-clamp-2 max-w-prose text-[13px] font-normal text-muted-foreground" title={tool?.description ?? undefined}>{tool?.description ?? tool?.title}</p>}
      </div>,
    },
    {
      id: "nature", label: t("mcp.nature"), sort: ({ name, tool }) => own(name) || (tool?.declared ?? null),
      cell: ({ name, tool }) => (
        <select aria-label={t("mcp.natureOf", { name })} disabled={readOnly} value={own(name)} onChange={(event) => set(name, event.target.value)}>
          <option value="">{tool ? t("mcp.declared", { nature: t(`mcp.nature_${tool.declared}`) }) : t("mcp.unset")}</option>
          {ToolNatureValues.map((nature) => <option key={nature} value={nature}>{t(`mcp.nature_${nature}`)}</option>)}
        </select>
      ),
    },
  ]
  return (
    <Section title={t("mcp.tools")} note={t("mcp.toolsNote")} tools={
      <Button busy={isFetching} disabled={!server.credentials.length} onClick={() => void result.refetch()}>{t("mcp.test")}</Button>
    }>
      <div role="status">
        {error ? <ErrorText error={error} /> : data && !isFetching ? <Status tone="clear">{t("mcp.answered", { count: data.length })}</Status> : null}
      </div>
      {rows.length ? <Table label={t("mcp.tools")} columns={columns} rows={rows} rowKey={({ name }) => name} />
        : isFetching ? <Loading rows={4} /> : !server.credentials.length && <p className="hint">{t("mcp.needsCredential")}</p>}
    </Section>
  )
}
