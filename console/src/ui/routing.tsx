import { Plus, Trash2 } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { Button, Field, IconButton, SelectField, TextField } from "./controls"
import { FieldSet, ListEntries } from "./entries"

// OpenRouter's provider preferences, forwarded as they are. Fields without a
// control stay untouched.

export type Routing = Record<string, unknown>

const LISTS = ["order", "only", "ignore", "quantizations"] as const
const FLAGS = ["allow_fallbacks", "require_parameters", "zdr", "enforce_distillable_text"] as const
const PRICES = ["prompt", "completion", "request", "image", "audio"] as const
const CUTOFFS = ["preferred_min_throughput", "preferred_max_latency"] as const
const SORTS = ["price", "throughput", "latency", "exacto"] as const

function put(value: Routing, name: string, next: unknown): Routing {
  const { [name]: _, ...others } = value
  return next === undefined || (typeof next === "object" && next !== null && !Object.keys(next).length) ? others : { ...others, [name]: next }
}

function DecimalField({ label, value, onChange }: { label: string; value: unknown; onChange: (value: string | undefined) => void }) {
  return (
    <Field label={label}>
      {(field) => <input {...field} type="number" min={0} step="any" inputMode="decimal" value={String(value ?? "")}
        onChange={(event) => onChange(event.target.value || undefined)} />}
    </Field>
  )
}

export function RoutingEntries({ value, onChange }: { value: Routing; onChange: (value: Routing | undefined) => void }) {
  const { t } = useTranslation()
  const set = (name: string, next: unknown) => {
    const result = put(value, name, next)
    onChange(Object.keys(result).length ? result : undefined)
  }
  const unset = { value: "", label: t("connect.default") }
  const sort = typeof value.sort === "object" && value.sort !== null ? value.sort as { by?: string; partition?: string } : { by: value.sort as string | undefined }
  const setSort = (next: { by?: string; partition?: string }) => {
    const { partition, ...others } = next
    if (partition) set("sort", next)
    else set("sort", Object.keys(others).length > 1 ? others : next.by || undefined)
  }
  return (
    <div className="routing">
      <div className="form-grid">
        <SelectField label={t("routing.sort")} value={sort.by ?? ""} onChange={(by) => setSort({ ...sort, by: by || undefined })}
          options={[unset, ...SORTS.map((item) => ({ value: item, label: t(`routing.sort_${item}`) }))]} />
        <SelectField label={t("routing.partition")} value={sort.partition ?? ""} onChange={(partition) => setSort({ ...sort, partition: partition || undefined })}
          options={[unset, { value: "model", label: t("routing.partition_model") }, { value: "none", label: t("routing.partition_none") }]} />
        <SelectField label={t("routing.data_collection")} value={String(value.data_collection ?? "")} onChange={(next) => set("data_collection", next || undefined)}
          options={[unset, { value: "allow", label: t("routing.allow") }, { value: "deny", label: t("routing.deny") }]} />
        {FLAGS.map((name) => (
          <SelectField key={name} label={t(`routing.${name}`)} value={value[name] === undefined ? "" : String(value[name])}
            onChange={(next) => set(name, next === "" ? undefined : next === "true")}
            options={[unset, { value: "true", label: t("state.yes") }, { value: "false", label: t("state.no") }]} />
        ))}
      </div>
      <div className="form-grid">
        {LISTS.map((name) => (
          <FieldSet key={name} label={t(`routing.${name}`)}>
            <ListEntries label={t(`routing.${name}`)} value={(value[name] as string[] | undefined) ?? []} onChange={(next) => set(name, next)} />
          </FieldSet>
        ))}
      </div>
      <FieldSet label={t("routing.max_price")} hint={t("routing.max_priceHint")}>
        <div className="form-grid narrow">
          {PRICES.map((name) => (
            <DecimalField key={name} label={t(`routing.${name}`)} value={(value.max_price as Routing | undefined)?.[name]}
              onChange={(next) => set("max_price", put((value.max_price as Routing | undefined) ?? {}, name, next === undefined ? undefined : Number(next)))} />
          ))}
        </div>
      </FieldSet>
      <div className="form-grid">
        {CUTOFFS.map((name) => <Cutoff key={name} label={t(`routing.${name}`)} value={value[name]} onChange={(next) => set(name, next)} />)}
      </div>
    </div>
  )
}

/** One number, or one for each percentile. */
function Cutoff({ label, value, onChange }: { label: string; value: unknown; onChange: (value: unknown) => void }) {
  const { t } = useTranslation()
  const [detailed, setDetailed] = useState(typeof value === "object")
  const parts = typeof value === "object" && value !== null ? value as Routing : {}
  return (
    <FieldSet label={label}>
      {detailed
        ? <div className="form-grid narrow">{["p50", "p75", "p90", "p99"].map((name) => (
            <DecimalField key={name} label={name} value={parts[name]} onChange={(next) => onChange(put(parts, name, next === undefined ? undefined : Number(next)))} />
          ))}</div>
        : <input type="number" min={0} step="any" inputMode="decimal" aria-label={label} value={String(value ?? "")}
            onChange={(event) => onChange(event.target.value === "" ? undefined : Number(event.target.value))} />}
      <Button variant="quiet" className="add" onClick={() => {
        onChange(undefined)
        setDetailed(!detailed)
      }}>{t(detailed ? "routing.oneValue" : "routing.percentiles")}</Button>
    </FieldSet>
  )
}

export function ModelRouting({ value, onChange }: { value: Record<string, Routing>; onChange: (value: Record<string, Routing> | undefined) => void }) {
  const { t } = useTranslation()
  const [rows, setRows] = useState(() => Object.entries(value))
  const change = (next: [string, Routing][]) => {
    setRows(next)
    const filled = next.map(([name, routing]): [string, Routing] => [name.trim(), routing]).filter(([name]) => name)
    onChange(filled.length ? Object.fromEntries(filled) : undefined)
  }
  const set = (index: number, row: [string, Routing]) => change(rows.map((item, i) => (i === index ? row : item)))
  return (
    <>
      {rows.map(([name, routing], index) => (
        <details key={index} className="fold" open={!name || undefined}>
          <summary>{name || t("routing.newModel")}</summary>
          <div className="inline-form">
            <TextField code label={t("routes.native")} value={name} onChange={(next) => set(index, [next, routing])} />
            <IconButton icon={Trash2} label={t("entries.remove", { item: name || index + 1 })} onClick={() => change(rows.filter((_, i) => i !== index))} />
          </div>
          <RoutingEntries value={routing} onChange={(next) => set(index, [name, next ?? {}])} />
        </details>
      ))}
      <Button className="add" onClick={() => setRows([...rows, ["", {}]])}><Plus size={14} aria-hidden />{t("provider.addModel")}</Button>
    </>
  )
}
