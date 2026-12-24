import { useMutation } from "@tanstack/react-query"
import { Suspense, use, useState, type KeyboardEvent } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import type { VendorModel } from "@/api/types"
import { Button, TextField } from "./controls"
import { Section } from "./page"
import { ErrorText, Loading } from "./states"
import { Status } from "./status"
import { loadTexts, say } from "./vendor-models/text"
import "./vendor-models/vendor-models.css"

interface Props {
  profile: string
  credential: string
  /** Vendor names that the form already has. */
  chosen: string[]
  onAdd: (models: string[]) => void
}

/** Rendering thousands of rows would stall the page. */
const SHOWN = 200

/** Asks the vendor only on request. Another account starts with an empty list. */
export function VendorModels(props: Props) {
  return (
    <Suspense fallback={<Loading rows={2} />}>
      <Picker key={`${props.profile}\n${props.credential}`} {...props} />
    </Suspense>
  )
}

function Picker({ profile, credential, chosen, onAdd }: Props) {
  const { i18n } = useTranslation()
  const text = say(use(loadTexts(i18n.language)))
  const [models, setModels] = useState<VendorModel[] | null>(null)
  const [cursor, setCursor] = useState<string | null>(null)
  const [search, setSearch] = useState("")
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set())

  const load = useMutation({
    mutationFn: (after: string | null) => call("GET /operator/profiles/{name}/credentials/{id}/models", {
      path: { name: profile, id: credential }, query: { cursor: after },
    }),
    onSuccess: (page, after) => {
      const before = after === null ? [] : models ?? []
      const known = new Set(before.map((model) => model.id))
      setModels([...before, ...page.models.filter((model) => !known.has(model.id))])
      setCursor(page.next_cursor)
      if (after === null) setSelected(new Set())
    },
  })

  const taken = new Set(chosen)
  const words = search.toLowerCase().trim()
  const found = models?.filter((model) => `${model.id} ${model.label ?? ""}`.toLowerCase().includes(words)) ?? []
  const shown = found.slice(0, SHOWN)
  const free = shown.filter((model) => !taken.has(model.id))
  const picked = [...selected].filter((id) => !taken.has(id))
  const toggle = (ids: string[], on: boolean) => {
    const next = new Set(selected)
    for (const id of ids) if (on) next.add(id); else next.delete(id)
    setSelected(next)
  }
  const { error } = load
  const refused = error instanceof ApiError && error.kind === "invalid" && error.field === "models"

  return (
    <Section title={text("title")} note={text("note")} tools={
      <Button busy={load.isPending} onClick={() => load.mutate(null)}>{text(models ? "reload" : "load")}</Button>
    }>
      <div className="vendor-models">
        {refused
          ? <p role="alert"><Status tone="fault">{text("failed", { reason: error.reason })}</Status></p>
          : <ErrorText error={error} />}
        {models?.length === 0 && !cursor && <p role="status">{text("empty")}</p>}
        {models && models.length > 0 && <>
          <TextField type="search" label={text("search")} value={search} onChange={setSearch} onKeyDown={keepForm} />
          {found.length === 0 && <p role="status">{text("none")}</p>}
          {shown.length > 0 && (
            <ul className="vendor-models-list" aria-label={text("title")}>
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
          {found.length > SHOWN && <p className="hint">{text("limited", { shown: SHOWN, total: found.length })}</p>}
        </>}
        {cursor && <p className="hint">{text("partial")}</p>}
        {models && (models.length > 0 || cursor) && (
          <div className="actions">
            <Button variant="primary" disabled={!picked.length} onClick={() => {
              onAdd(picked)
              setSelected(new Set())
            }}>{text("add", { count: picked.length })}</Button>
            <Button disabled={!free.some((model) => !selected.has(model.id))} onClick={() => toggle(free.map((model) => model.id), true)}>{text("all")}</Button>
            {cursor && <Button busy={load.isPending} onClick={() => load.mutate(cursor)}>{text("more")}</Button>}
          </div>
        )}
        <Manual text={text} taken={taken} onAdd={onAdd} />
      </div>
    </Section>
  )
}

function Manual({ text, taken, onAdd }: { text: ReturnType<typeof say>; taken: Set<string>; onAdd: Props["onAdd"] }) {
  const [typed, setTyped] = useState("")
  const names = [...new Set(typed.split(/[,，\n]/).map((name) => name.trim()).filter(Boolean))]
  const add = () => {
    const fresh = names.filter((name) => !taken.has(name))
    if (fresh.length) onAdd(fresh)
    setTyped("")
  }
  return (
    <div className="with-action">
      <TextField code label={text("manual")} hint={text("manualHint")} value={typed} onChange={setTyped} onKeyDown={(event) => {
        if (event.key !== "Enter" || event.nativeEvent.isComposing) return
        event.preventDefault()
        add()
      }} />
      <Button disabled={!names.length} onClick={add}>{text("manualAdd")}</Button>
    </div>
  )
}

/** Enter must not submit the form around this list. */
function keepForm(event: KeyboardEvent) {
  if (event.key === "Enter") event.preventDefault()
}
