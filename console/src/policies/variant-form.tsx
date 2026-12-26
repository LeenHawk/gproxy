import { useState } from "react"
import type { ConfigDocument, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { SelectField, TextField } from "@/ui/controls"
import { Form, Picks as PickList } from "./fields"
import { dedicated, modelTaken, suggested, type Preset } from "./presets"
import { RewriteLine } from "./rewrites"
import { useText } from "./text"
import { rewritesFor, SETTINGS, variantOf, withVariant, type Picks } from "./variants"

/** Gives a model a further name with settings of its own, or changes those of such a name. */
export function VariantForm({ document, edit, provider, name, onClose }: { document: ConfigDocument; edit: Edit; provider: Provider; name: string; onClose: () => void }) {
  const { say } = useText()
  const [existing] = useState(() => variantOf(document, provider.id, name))
  const [picks, setPicks] = useState<Picks>(existing?.picks ?? {})
  const [typed, setTyped] = useState<string | null>(null)
  const own = SETTINGS.filter((preset) => dedicated(preset, provider))
  const others = SETTINGS.filter((preset) => !own.includes(preset) && preset.section !== "openrouter" && preset.section !== "vercel")
  const chosen = SETTINGS.filter(({ id }) => picks[id]?.length)
  const alias = typed ?? chosen.reduce((text, preset) => suggested(preset, text, picks[preset.id]!), name)
  const rewrites = rewritesFor(picks)
  const field = (preset: Preset) => {
    const value = picks[preset.id] ?? []
    const options = preset.choices!.map((item) => ({ value: item, label: item }))
    const set = (next: string[]) => setPicks({ ...picks, [preset.id]: next })
    const label = preset.name as string
    return preset.many
      ? <PickList key={preset.id} label={label} value={value} options={options} onChange={set} free={say("preset_other")} />
      : <SelectField searchable={false} key={preset.id} label={label} value={value[0] ?? ""} options={[{ value: "", label: say("variant_unset") }, ...options]} onChange={(next) => set(next ? [next] : [])} />
  }
  return (
    <Form title={say(existing ? "variant_edit" : "variant_add", { name })} onClose={onClose} problem={!existing && !chosen.length ? say("choose_one") : undefined}
      onSave={() => edit((current) => withVariant(current, provider.id, existing ? name : alias.trim(), picks, say("variants"), existing ? undefined : name))}>
      <div className="form-grid">{own.map(field)}</div>
      <details className="fold" open={others.some(({ id }) => picks[id]?.length) || undefined}>
        <summary>{say("variant_formats")}</summary>
        <div className="form-grid">{others.map(field)}</div>
      </details>
      {!existing && chosen.length > 0 && <TextField code required label={say("preset_alias")} hint={say("preset_alias_hint", { model: name })} value={alias}
        error={modelTaken(document, alias.trim()) ? say("id_taken") : undefined} onChange={setTyped} />}
      {rewrites.length > 0 && <div>
        <h3>{say("preset_content")}</h3>
        <ul className="policy-rows" aria-label={say("preset_content")}>{rewrites.map((rule) => <li key={rule.name}><RewriteLine rule={rule} /></li>)}</ul>
      </div>}
    </Form>
  )
}
