import { useInfiniteQuery } from "@tanstack/react-query"
import { ListChecks, RotateCw } from "lucide-react"
import { Suspense, use, useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import { Button, IconButton, SelectField } from "./controls"
import { Dialog, useSubmit } from "./dialog"
import { Pager, usePaging } from "./pager"
import { keepForm, SearchBox } from "./provider-parts"
import { ErrorText, Loading } from "./states"
import { Status } from "./status"
import { loadTexts, say } from "./vendor-models/text"
import "./vendor-models/vendor-models.css"

interface Props {
  profile: string
  /** Accounts of one vendor can offer different models. */
  credentials: string[]
  /** Vendor names that the form already has. */
  chosen: string[]
  onAdd: (models: string[]) => void
  onClose: () => void
}

/** Asks the vendor when it is opened, and again only on request. */
export function VendorModels(props: Props) {
  return <Suspense fallback={null}><Picker {...props} /></Suspense>
}

function Picker({ profile, credentials, chosen, onAdd, onClose }: Props) {
  const { t, i18n } = useTranslation()
  const text = say(use(loadTexts(i18n.language)))
  const [credential, setCredential] = useState(credentials[0] ?? "")
  const [search, setSearch] = useState("")
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set())

  const list = useInfiniteQuery({
    queryKey: ["vendor-models", profile, credential],
    queryFn: ({ pageParam, signal }) => call("GET /operator/profiles/{name}/credentials/{id}/models", {
      path: { name: profile, id: credential }, query: { cursor: pageParam }, signal,
    }),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_cursor,
    staleTime: Infinity,
    refetchOnReconnect: false,
  })

  const models = [...new Map(list.data?.pages.flatMap((page) => page.models).map((model) => [model.id, model])).values()]
  const taken = new Set(chosen)
  const words = search.toLowerCase().trim()
  const found = models.filter((model) => `${model.id} ${model.label ?? ""}`.toLowerCase().includes(words))
  const paging = usePaging(found.length, `${credential} ${words}`)
  const shown = found.slice(paging.start, paging.end)
  const free = found.filter((model) => !taken.has(model.id) && !selected.has(model.id))
  const picked = [...selected].filter((id) => !taken.has(id))
  const toggle = (ids: string[], on: boolean) => {
    const next = new Set(selected)
    for (const id of ids) if (on) next.add(id); else next.delete(id)
    setSelected(next)
  }
  const { error } = list
  const refused = error instanceof ApiError && error.kind === "invalid" && error.field === "models"

  const submit = useSubmit(() => onAdd(picked), onClose)
  return (
    <Dialog wide title={text("title")} onClose={onClose} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button variant="primary" busy={submit.busy} disabled={!picked.length} onClick={submit.submit}>{text("add", { count: picked.length })}</Button>
    </>}>
      <ErrorText error={submit.error} />
      {credentials.length > 1 && <SelectField searchable label={t("routes.credential")} value={credential}
        options={credentials.map((id) => ({ value: id, label: id }))}
        onChange={(next) => {
          setCredential(next)
          setSelected(new Set())
        }} />}
      <div className="flex items-center gap-1">
        <SearchBox className="flex-1" label={text("search")} value={search} onChange={setSearch} />
        <Button variant="quiet" disabled={!free.length} onClick={() => toggle(free.map((model) => model.id), true)}>
          <ListChecks size={16} aria-hidden data-icon="inline-start" />{text("all")}
        </Button>
        <IconButton icon={RotateCw} label={text("reload")} disabled={list.isFetching} onClick={() => void list.refetch()} />
      </div>
      {refused
        ? <p role="alert"><Status tone="fault">{text("failed", { reason: error.reason })}</Status></p>
        : <ErrorText error={error} />}
      {list.isPending && <Loading rows={6} />}
      {list.data && !found.length && <p role="status" className="py-6 text-center text-muted-foreground">
        {text(models.length || list.hasNextPage ? "none" : "empty")}
      </p>}
      {shown.length > 0 && (
        <ul className="vendor-models" aria-label={text("title")} aria-busy={list.isFetching || undefined}>
          {shown.map(({ id, label }) => (
            <li key={id}>
              <label>
                <input type="checkbox" checked={taken.has(id) || selected.has(id)} disabled={taken.has(id)}
                  onKeyDown={keepForm} onChange={(event) => toggle([id], event.target.checked)} />
                <span><code>{id}</code>{label && <small>{label}</small>}</span>
                {taken.has(id) && <small>{text("added")}</small>}
              </label>
            </li>
          ))}
        </ul>
      )}
      {(found.length > 0 || list.hasNextPage) && <Pager paging={paging} label={text("title")} busy={list.isFetchingNextPage}
        more={list.hasNextPage ? () => void list.fetchNextPage() : undefined} />}
    </Dialog>
  )
}
