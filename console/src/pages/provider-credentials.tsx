import { KeyRound, Link2, ListPlus, Play, Plus, RefreshCw, SlidersHorizontal, Unlink } from "lucide-react"
import { useId, useState } from "react"
import { useTranslation } from "react-i18next"
import { useCredentials, useUpstreams } from "@/api/queries"
import type { CredentialRef, Provider } from "@/api/types"
import { Input } from "@/components/ui/input"
import { advanced } from "@/lib/advanced"
import { credentialName } from "@/lib/credentials"
import { useDraft } from "@/lib/draft"
import { useProfiles } from "@/lib/profiles"
import { useStore } from "@/lib/store"
import { Actions, Button, type MenuItem } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Pager, usePaging } from "@/ui/pager"
import { Panel } from "@/ui/provider-parts"
import { CredentialDialog, type Stored } from "./credential-dialog"
import { CredentialPage, CredentialState } from "./credential"
import { CredentialImport } from "./credential-import"
import { CredentialTest } from "./credential-test"

/** The accounts of a provider and how they share its requests. */
export function ProviderCredentials({ provider, change }: { provider: Provider; change: (next: Partial<Provider>) => void }) {
  const { t } = useTranslation()
  const { document } = useDraft()
  const stored = useCredentials()
  const upstreams = useUpstreams()
  const profiles = useProfiles()
  const raw = useStore(advanced)
  const [dialog, setDialog] = useState<{ stored?: Stored } | null>(null)
  const [importing, setImporting] = useState(false)
  const [testing, setTesting] = useState<string | null>(null)
  const [details, setDetails] = useState<string | null>(null)
  const [detaching, setDetaching] = useState<string | null>(null)
  const view = profiles.data?.find((item) => item.name === provider.profile)
  const taken = new Set(document?.providers.flatMap((item) => item.credentials.map((credential) => credential.id)))
  // Unassigned ones can come back, unless they were deleted.
  const free = view?.credential_ids.filter((id) => !taken.has(id) && stored.data?.some((item) => item.id === id && item.version !== null)) ?? []
  const paging = usePaging(provider.credentials.length)
  const states = new Map(upstreams.data?.map((item) => [item.credential_id, item]))
  const { credentials } = provider
  /** A single credential takes all requests, so it needs no share. */
  const shared = raw || credentials.length > 1 || credentials.some((item) => item.weight !== null || item.slots !== null)
  const set = (id: string, next: Partial<CredentialRef>) =>
    change({ credentials: credentials.map((item) => (item.id === id ? { ...item, ...next } : item)) })
  return (
    <Panel title={t("nav.credentials")} count={credentials.length} tools={<>
      <Button variant="quiet" onClick={() => setImporting(true)}><ListPlus size={16} aria-hidden data-icon="inline-start" />{t("credentialImport.title")}</Button>
      <Button onClick={() => setDialog({})}><Plus size={16} aria-hidden data-icon="inline-start" />{t("credentials.add")}</Button>
    </>}>
      {credentials.length === 0
        ? <p className="border-y border-border py-6 text-muted-foreground">{t("provider.noCredentials")}</p>
        : (
          <ul className="border-t border-border">
            {credentials.slice(paging.start, paging.end).map((item) => {
              const { id } = item
              const known = stored.data?.find((credential) => credential.id === id) ?? { id, version: null, enabled: true, providers: [] }
              const missing = stored.data !== undefined && known.version === null
              const items: MenuItem[] = [
                { icon: SlidersHorizontal, label: t("routes.openCredential"), onSelect: () => setDetails(id) },
                ...(known.version !== null ? [
                  { icon: Play, label: t("credentialTest.open"), onSelect: () => setTesting(id) },
                  { icon: RefreshCw, label: t("credential.replace"), onSelect: () => setDialog({ stored: known }) },
                ] : []),
                { icon: Unlink, label: t("provider.detach"), danger: true, onSelect: () => setDetaching(id) },
              ]
              return (
                <li key={id} className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2.5 border-b border-border py-3">
                  <KeyRound size={17} aria-hidden className="mt-0.5 text-muted-foreground" />
                  <div className="min-w-0">
                    <button type="button" className="link font-medium" onClick={() => setDetails(id)}>{credentialName(item)}</button>
                    {item.label && <small className="block text-muted-foreground">{id}</small>}
                    <div className="flex items-center justify-between gap-3">
                      <div className="min-w-0 text-[13px] text-muted-foreground">{stored.data && <CredentialState item={known} upstream={states.get(id)} now={upstreams.dataUpdatedAt} />}</div>
                      <Actions label={t("provider.actionsFor", { name: id })} items={items} />
                    </div>
                    {missing && <Button className="mt-2" onClick={() => setDialog({ stored: known })}>{t("credential.add")}</Button>}
                    {shared && <div className="mt-2 flex flex-wrap gap-x-4 gap-y-2">
                      <Share label={t("providers.weight")} value={item.weight} onChange={(weight) => set(id, { weight })} />
                      <Share label={t("provider.slots")} value={item.slots} onChange={(slots) => set(id, { slots })} />
                    </div>}
                  </div>
                </li>
              )
            })}
          </ul>
        )}
      <Pager paging={paging} label={t("nav.credentials")} />
      {free.length > 0 && <div className="mt-2 grid justify-items-start">
        {free.map((id) => (
          <Button key={id} variant="quiet" onClick={() => change({ credentials: [...credentials, { id, weight: null, slots: null }] })}>
            <Link2 size={16} aria-hidden data-icon="inline-start" />{t("provider.attach", { id })}
          </Button>
        ))}
      </div>}
      {details && <CredentialPage id={details} onClose={() => setDetails(null)} />}
      {dialog && <CredentialDialog provider={provider} stored={dialog.stored} onClose={() => setDialog(null)} />}
      {importing && <CredentialImport provider={provider} onClose={() => setImporting(false)} />}
      {testing !== null && <CredentialTest credentials={[testing]} onClose={() => setTesting(null)} />}
      {detaching !== null && (
        <Confirm danger title={t("provider.detachTitle", { id: detaching })} action={t("provider.detach")} onClose={() => setDetaching(null)}
          run={async () => change({ credentials: credentials.filter((item) => item.id !== detaching) })}>
          <p>{t("provider.detachBody")}</p>
        </Confirm>
      )}
    </Panel>
  )
}

/** A short number beside its label. An empty one is not set. */
function Share({ label, value, onChange }: { label: string; value: number | null; onChange: (value: number | null) => void }) {
  const id = useId()
  return (
    <div className="flex items-center gap-2">
      <label htmlFor={id} className="text-xs text-muted-foreground">{label}</label>
      <Input id={id} type="number" inputMode="numeric" min={0} step={1} className="w-20 tabular-nums" placeholder="–" value={value?.toString() ?? ""}
        onChange={(event) => {
          const number = Number(event.target.value)
          onChange(event.target.value === "" || !Number.isSafeInteger(number) ? null : number)
        }} />
    </div>
  )
}
