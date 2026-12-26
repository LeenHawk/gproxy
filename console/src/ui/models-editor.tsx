import { ArrowRight, ClipboardPaste, ListPlus, Pencil, Plus, Trash2 } from "lucide-react"
import { useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { ModelRoute, Provider } from "@/api/types"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { equal } from "@/lib/document"
import { invalidRows, pendingRows, type ModelRow } from "@/lib/model-rows"
import { cn } from "@/lib/utils"
import { Button, Field, IconButton, Menu, type MenuItem } from "./controls"
import { Dialog } from "./dialog"
import { ModelRouting, RouteSummary } from "./model-routing"
import { Pager, usePaging } from "./pager"
import { FormSection, Panel, SearchBox } from "./provider-parts"
import { ErrorText } from "./states"
import { VendorModels } from "./vendor-models"

type Routes = Record<string, ModelRoute>

export interface RowActions { name: string; native: string; incomplete: boolean; onEdit: () => void; onRemove: () => void; onRoute: () => void }

interface Props {
  models: Record<string, string>
  /** Settings by public model. Without them only the names can be edited. */
  routes?: Routes
  provider?: Provider
  onChange: (models: Record<string, string>, routes: Routes) => void
  onInvalid?: (invalid: boolean) => void
  /** What a saved model can do beyond its names, and what there is to say about it. */
  extras?: { actions: (row: RowActions) => ReactNode; note: (name: string, native: string) => ReactNode }
  /** Stores the account of a new provider, so that its vendor can be asked. */
  connect?: { label: string; busy: boolean; error: unknown; run: () => Promise<boolean> }
  /** Lays the list out as a section of the form around it. */
  section?: boolean
  footer?: ReactNode
}

/** Longer lists get a search. */
const SEARCHED = 8

const isBlank = ([name, native]: ModelRow) => !name.trim() && !native.trim()

/** Only complete, distinct names fit the map that the document stores. */
function collect(rows: ModelRow[]) {
  const filled = new Map<string, string>()
  const routes = new Map<string, ModelRoute>()
  let invalid = false
  for (const row of rows) {
    const [name, native, route] = row
    const id = name.trim()
    if (id && !filled.has(id)) {
      filled.set(id, native.trim() || id)
      if (route) routes.set(id, route)
      if (repeats(row)) invalid = true
    } else if (id || native.trim()) invalid = true
  }
  return { models: Object.fromEntries(filled), routes: Object.fromEntries(routes), invalid }
}

/** The routing already lists this upstream model. */
const repeats = ([name, native, route]: ModelRow) =>
  !!route?.alternatives?.some(({ model }) => model === (native.trim() || name.trim()))

const rowsOf = (models: Record<string, string>, routes?: Routes) =>
  Object.entries(models).map(([name, native]): ModelRow => [name, native, routes?.[name]])

function parse(text: string): ModelRow[] {
  return text.split("\n").map((line) => line.trim()).filter(Boolean).map((line): ModelRow => {
    const [name = "", native = ""] = line.split(/\s*[=\t]\s*/, 2)
    return [name, native || name]
  })
}

/** Rows keep their place while a name is typed. */
export function ModelsEditor({ models, routes, provider, extras, onChange, onInvalid, connect, section, footer }: Props) {
  const { t } = useTranslation()
  const [rows, setRows] = useState<ModelRow[]>(() =>
    (provider && invalidRows.get()[provider.id]) || rowsOf(models, routes))
  const [seen, setSeen] = useState({ models, routes })
  const [routing, setRouting] = useState<number | null>(null)
  const [dialog, setDialog] = useState<"pick" | "paste" | null>(null)
  const [bulk, setBulk] = useState("")
  const [search, setSearch] = useState("")
  const [editing, setEditing] = useState<number | null>(null)
  const [adding, setAdding] = useState(false)
  const body = useRef<HTMLTableSectionElement>(null)
  const adder = useRef<HTMLButtonElement>(null)
  const words = search.toLowerCase().trim()

  // Discarding or merging the draft replaces the models from outside.
  if (models !== seen.models || routes !== seen.routes) {
    setSeen({ models, routes })
    const own = collect(rows)
    if (!own.invalid && !(equal(own.models, models) && equal(own.routes, routes ?? {}))) setRows(rowsOf(models, routes))
  }

  const apply = (next: ModelRow[]) => {
    setRows(next)
    const { models: filled, routes: kept, invalid } = collect(next)
    onInvalid?.(invalid)
    if (provider) pendingRows(provider.id, invalid ? next : undefined)
    if (!invalid) onChange(filled, kept)
  }
  const set = (index: number, row: ModelRow) => apply(rows.map((item, i) => (i === index ? row : item)))
  const add = () => {
    setSearch("")
    setAdding(true)
    setRows([...rows.filter((row) => !isBlank(row)), ["", ""]])
    requestAnimationFrame(() => body.current?.querySelector<HTMLElement>("tr:last-child textarea")?.focus())
  }
  const remove = (index: number) => {
    apply(rows.filter((_, i) => i !== index))
    // The button of the last row is gone, and the focus with it.
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) adder.current?.focus()
    })
  }
  const pasted = parse(bulk)
  /** A pasted name that exists already gets the new target. */
  const paste = () => {
    const known = new Set(rows.map(([name]) => name.trim()))
    const targets = new Map(pasted.map(([name, native]) => [name, native]))
    apply([
      ...rows.filter((row) => !isBlank(row)).map(([name, native, route]): ModelRow => [name, targets.get(name.trim()) ?? native, route]),
      ...pasted.filter(([name]) => !known.has(name)),
    ])
    setBulk("")
    setDialog(null)
  }
  /** Enter walks through the cells and ends in a new row. */
  const walk = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key !== "Enter" || event.nativeEvent.isComposing) return
    event.preventDefault()
    const cells = [...(body.current?.querySelectorAll("textarea") ?? [])]
    const next = cells[cells.indexOf(event.currentTarget) + 1]
    if (next) next.focus()
    else if (paging.page < paging.pages) {
      paging.go(paging.page + 1)
      requestAnimationFrame(() => body.current?.querySelector("textarea")?.focus())
    }
    else if (!words) add()
  }

  const routed = routing === null ? undefined : rows[routing]
  const names = new Set<string>()
  const listed = rows.map((row, index) => {
    const name = row[0].trim()
    const error = name && names.has(name) ? t("provider.duplicateModel")
      : !name && row[1].trim() ? t("issue.required") : undefined
    names.add(name)
    return { row, index, error, repeated: repeats(row) ? t("provider.repeatedNative") : undefined }
  })
  const found = words ? listed.filter(({ row, index, error, repeated }) => editing === index || error || repeated || isBlank(row)
    || [row[0], row[1], ...(row[2]?.alternatives ?? []).map(({ model }) => model)].join("\n").toLowerCase().includes(words)) : listed
  const paging = usePaging(found.length, words)
  if (adding) {
    setAdding(false)
    paging.go(Infinity)
  }
  // A row with a mistake is on every page.
  const shown = found.filter(({ error, repeated }, i) => (i >= paging.start && i < paging.end) || error || repeated)

  const credentials = provider?.profile ? provider.credentials.map(({ id }) => id) : []
  const pick = async () => {
    if (credentials.length) setDialog("pick")
    else if (await connect?.run()) setDialog("pick")
  }

  const imports: MenuItem[] = []
  if (credentials.length || connect) imports.push({
    icon: ListPlus, label: credentials.length || !connect ? t("provider.pick") : connect.label,
    disabled: connect?.busy, onSelect: () => void pick(),
  })
  imports.push({ icon: ClipboardPaste, label: t("provider.paste"), onSelect: () => setDialog("paste") })
  const edit = (index: number) => {
    const field = body.current?.querySelector<HTMLTextAreaElement>(`tr[data-index="${index}"] textarea`)
    field?.focus()
    field?.select()
  }

  // The rows that are not stored yet would be lost.
  const incomplete = !!extras && collect(rows).invalid
  const title = t("providers.models")
  const count = rows.filter((row) => !isBlank(row)).length
  const tools = (
    <>
      <div className={cn("hidden @lg/models:flex", section && "gap-2")}>
        {imports.map(({ label, icon: Icon, disabled, onSelect }) =>
          <Button key={label} variant={section ? "outline" : "quiet"} busy={disabled} onClick={onSelect}>
            {Icon && <Icon aria-hidden data-icon="inline-start" />}{label}
          </Button>)}
      </div>
      <div className="@lg/models:hidden">
        <Menu label={t("provider.import")} named items={imports} />
      </div>
      <Button ref={adder} variant={provider && !section ? "primary" : "outline"} onClick={add}><Plus aria-hidden data-icon="inline-start" />{t("provider.addModel")}</Button>
    </>
  )
  const content = (
    <>
      <ErrorText error={connect?.error} />
      {(rows.length > SEARCHED || search) && <SearchBox className="mb-2 max-w-xs" label={t("provider.searchModels")} value={search} onChange={value => { setEditing(null); setSearch(value) }} />}
      {rows.length === 0
        ? <p className={cn("text-muted-foreground", !section && "border-y border-border py-6")}>{t("provider.noModels")}</p>
        : (
          <Table className="table-fixed mapping" aria-label={t("providers.models")}>
            <TableHeader>
              <TableRow className="border-border hover:bg-transparent">
                <TableHead scope="col" className="h-8 pl-0 text-xs text-muted-foreground">{t("routes.model")}</TableHead>
                <TableHead aria-hidden className="w-6 p-0" />
                <TableHead scope="col" className="h-8 text-xs text-muted-foreground">{t("routes.native")}</TableHead>
                <TableHead scope="col" className={cn("p-0", extras ? "w-[calc(var(--control)*3)] sm:w-[calc(var(--control)*5)]" : "w-[calc(var(--control)*2)]")}><span className="sr-only">{t("provider.actions")}</span></TableHead>
              </TableRow>
            </TableHeader>
            <TableBody ref={body}>
              {shown.map(({ row: [name, native, route], index, error, repeated }) => (
                <TableRow key={index} data-index={index} className="border-border align-top hover:bg-transparent"
                  onFocus={() => setEditing(index)}>
                  <TableCell className="p-0 py-0.5 align-top whitespace-normal">
                    <NameCell label={`${t("routes.model")} ${index + 1}`} value={name} error={error} onKeyDown={walk} onChange={(value) => set(index, [value, native, route])} />
                  </TableCell>
                  <TableCell aria-hidden className="p-0 py-0.5 align-top text-muted-foreground">
                    <span className="grid h-(--control) place-items-center"><ArrowRight size={14} /></span>
                  </TableCell>
                  <TableCell className="p-0 py-0.5 align-top whitespace-normal">
                    <NameCell label={`${t("routes.native")} ${index + 1}`} value={native} placeholder={name} plain={native.trim() === name.trim()} error={repeated}
                      onKeyDown={walk} onChange={(value) => set(index, [name, value, route])} />
                    {route && <RouteSummary route={route} />}
                    {extras && !error && <div className="px-2 pb-1 leading-4 empty:hidden">{extras.note(name.trim(), native.trim() || name.trim())}</div>}
                  </TableCell>
                  <TableCell className="p-0 py-0.5 text-right align-top text-muted-foreground">
                    {extras
                      ? <Actions render={extras.actions} row={{
                          name: name.trim(), native: native.trim() || name.trim(), incomplete: incomplete || !Object.hasOwn(models, name.trim()),
                          onEdit: () => edit(index), onRemove: () => remove(index), onRoute: () => setRouting(index),
                        }} />
                      : <div className="flex justify-end">
                          <IconButton icon={Pencil} label={t("provider.editModel", { name })} onClick={() => edit(index)} />
                          <IconButton className="icon-button remove" icon={Trash2} label={t("provider.removeModel", { name })} onClick={() => remove(index)} />
                        </div>}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
      {rows.length > 0 && !shown.length && <p role="status" className="py-4 text-muted-foreground">{t("provider.noMatch")}</p>}
      <Pager paging={paging} label={title} />

      {dialog === "pick" && provider?.profile && credentials.length > 0 && (
        <VendorModels profile={provider.profile} credentials={credentials} chosen={rows.map(([name, native]) => native.trim() || name.trim())}
          onClose={() => setDialog(null)}
          onAdd={(ids) => {
            setAdding(true)
            apply([...rows.filter((row) => !isBlank(row)), ...ids.map((id): ModelRow => [id, id])])
          }} />
      )}
      {provider && routing !== null && routed && (
        <ModelRouting provider={provider} name={routed[0].trim()} native={routed[1].trim() || routed[0].trim()} route={routed[2]}
          onSave={(native, route) => set(routing, [routed[0], native, route])} onClose={() => setRouting(null)} />
      )}
      {dialog === "paste" && (
        <Dialog title={t("provider.paste")} onClose={() => setDialog(null)} footer={<>
          <Button onClick={() => setDialog(null)}>{t("action.cancel")}</Button>
          <Button variant="primary" disabled={!pasted.length} onClick={paste}>{t("provider.pasteAdd", { count: pasted.length })}</Button>
        </>}>
          <Field label={t("provider.pasteLabel")}>
            {(field) => <textarea {...field} className="code" rows={10} spellCheck={false} autoCapitalize="none" value={bulk}
              placeholder={"gpt-5 = openai/gpt-5\nclaude-sonnet-4-5"} onChange={(event) => setBulk(event.target.value)} />}
          </Field>
        </Dialog>
      )}
    </>
  )
  if (!section) return <Panel className="@container/models" title={title} count={count} tools={tools}>{content}</Panel>
  return (
    <FormSection title={count ? `${title} ${count}` : title}>
      <div className="@container/models">
        <div className="mb-3 flex flex-wrap items-center gap-2">{tools}</div>
        {content}
        {footer && <div className="mt-5">{footer}</div>}
      </div>
    </FormSection>
  )
}

const Actions = ({ render, row }: { render: (row: RowActions) => ReactNode; row: RowActions }) => render(row)

/** Reads as text until it is edited. A copy of the text behind the input makes long names wrap in full. */
function NameCell({ label, value, onChange, error, placeholder, plain, onKeyDown }: {
  label: string
  value: string
  onChange: (value: string) => void
  error?: string
  placeholder?: string
  /** The name says nothing new. */
  plain?: boolean
  onKeyDown: (event: KeyboardEvent<HTMLTextAreaElement>) => void
}) {
  const id = useId()
  const type = "col-start-1 row-start-1 block w-full min-w-0 rounded-md border px-2 py-[7px] font-mono text-[13px] leading-5 whitespace-pre-wrap [overflow-wrap:anywhere] pointer-coarse:py-[9px] pointer-coarse:text-base pointer-coarse:leading-6"
  return (
    <>
      <div className="grid">
        <span aria-hidden className={cn(type, "invisible border-transparent")}>{value || placeholder}{"\u200b"}</span>
        <textarea rows={1} aria-label={label} aria-invalid={error ? true : undefined} aria-describedby={error && id}
          className={cn(type, "h-full resize-none overflow-hidden border-transparent bg-transparent placeholder:text-muted-foreground",
            "hover:bg-muted hover:border-input focus:border-ring focus:bg-background focus:text-foreground focus:outline-none focus:ring-1 focus:ring-ring disabled:hover:border-transparent",
            plain && "text-muted-foreground", error && "border-destructive")}
          value={value} placeholder={placeholder} spellCheck={false} autoCapitalize="none" autoCorrect="off" autoComplete="off"
          onKeyDown={onKeyDown} onChange={(event) => onChange(event.target.value.replace(/\s*\n\s*/g, ""))} />
      </div>
      {error && <p id={id} className="px-2 pt-0.5 pb-1 text-xs text-destructive">{error}</p>}
    </>
  )
}
