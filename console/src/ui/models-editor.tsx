import { Trash2 } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { Provider } from "@/api/types"
import { invalidRows, pendingRows, type ModelRow } from "@/lib/model-rows"
import { VendorModels } from "./vendor-models"
import { Button, IconButton, SelectField, TextField } from "./controls"
import { Section } from "./page"

/**
 * Rows keep their place while a name is typed. Only complete, distinct names
 * are passed on, because the document stores them as a map.
 */
interface Props {
  models: Record<string, string>
  provider?: Provider
  onChange: (models: Record<string, string>) => void
  onInvalid?: (invalid: boolean) => void
}

export function ModelsEditor({ models, provider, onChange, onInvalid }: Props) {
  const { t } = useTranslation()
  const [rows, setRows] = useState<ModelRow[]>(() =>
    (provider && invalidRows.get()[provider.id]) || Object.entries(models))
  const [bulk, setBulk] = useState<string | null>(null)
  const [selected, select] = useState("")
  const credentials = provider?.credentials.map(({ id }) => id) ?? []
  const credential = credentials.includes(selected) ? selected : credentials[0]
  const apply = (next: ModelRow[]) => {
    setRows(next)
    const filled = new Map<string, string>()
    let invalid = false
    for (const [name, native] of next) {
      const id = name.trim()
      if (!id || filled.has(id)) {
        if (id || native.trim()) invalid = true
        continue
      }
      filled.set(id, native.trim() || id)
    }
    onInvalid?.(invalid)
    if (provider) pendingRows(provider.id, invalid ? next : undefined)
    if (!invalid) onChange(Object.fromEntries(filled))
  }
  const set = (index: number, row: [string, string]) => apply(rows.map((item, i) => (i === index ? row : item)))
  const paste = () => {
    const added = (bulk ?? "").split("\n").map((line) => line.trim()).filter(Boolean).map((line): [string, string] => {
      const [name = "", native = ""] = line.split(/\s*[=\t]\s*/, 2)
      return [name, native || name]
    })
    const names = new Set(added.map(([name]) => name))
    apply([...rows.filter(([name]) => name && !names.has(name)), ...added])
    setBulk(null)
  }
  const duplicate = (name: string, index: number) => name !== "" && rows.findIndex(([other]) => other.trim() === name.trim()) !== index
  return (
    <>
    {provider?.profile && credential && <>
      {credentials.length > 1 && <SelectField label={t("routes.credential")} value={credential} onChange={select}
        options={credentials.map((id) => ({ value: id, label: id }))} />}
      <VendorModels profile={provider.profile} credential={credential}
        chosen={rows.map(([name, native]) => native || name)}
        onAdd={(ids) => apply([...rows.filter(([name, native]) => name || native), ...ids.map((id): ModelRow => [id, id])])} />
    </>}
    <Section title={t("providers.models")} note={t("provider.modelsNote")} tools={<>
      <Button variant="quiet" onClick={() => setBulk(bulk === null ? "" : null)}>{t("provider.paste")}</Button>
      <Button onClick={() => setRows([...rows, ["", ""]])}>{t("provider.addModel")}</Button>
    </>}>
      {bulk !== null && (
        <div className="field">
          <label htmlFor="bulk">{t("provider.pasteLabel")}</label>
          <textarea id="bulk" className="code" rows={5} spellCheck={false} value={bulk} placeholder={`${t("routes.model")} = ${t("routes.native")}`}
            onChange={(event) => setBulk(event.target.value)} />
          <div className="actions"><Button onClick={paste} disabled={!bulk.trim()}>{t("provider.pasteApply")}</Button></div>
        </div>
      )}
      {rows.length === 0 && <p className="hint">{t("provider.noModels")}</p>}
      <ul className="pairs">
        {rows.map(([name, native], i) => (
          <li key={i}>
            <TextField code label={t("routes.model")} value={name} onChange={(value) => set(i, [value, native])}
              error={duplicate(name, i) ? t("provider.duplicateModel") : !name.trim() && native.trim() ? t("issue.required") : undefined} />
            <TextField code label={t("routes.native")} value={native} placeholder={name} onChange={(value) => set(i, [name, value])} />
            <IconButton icon={Trash2} label={t("provider.removeModel", { name })} onClick={() => apply(rows.filter((_, j) => j !== i))} />
          </li>
        ))}
      </ul>
    </Section>
    </>
  )
}
