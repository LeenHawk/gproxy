import { useState } from "react"
import type { Edition } from "@/api/types"
import { equal } from "@/lib/document"
import { SelectField } from "@/ui/controls"
import { TimeField } from "./fields"
import { useText } from "./text"

/** Published versions never change, because running requests are settled by them. */
export function useNextVersion<T>(editions: Edition<T>[], edition: Edition<T>, published: boolean) {
  const { say } = useText()
  const [from, setFrom] = useState<number | null>(edition.version === 0 || published ? null : edition.from_ms)
  const siblings = editions.filter(({ id }) => id === edition.id)
  const isNew = edition.version === 0
  const appended = isNew || published
  const previous = siblings.filter(({ version }) => version < (appended ? Infinity : edition.version)).sort((a, b) => a.version - b.version).at(-1)
  const [opened] = useState(() => Date.now())
  const at = from ?? opened
  const late = previous && (at <= previous.from_ms || at < (previous.until_ms ?? 0)) ? say("version_order", { version: previous.version }) : undefined
  return {
    problem: late,
    fields: (
      <div className="form-grid">
        <SelectField label={say("from")} hint={say(isNew ? "from_hint" : published ? "from_hint_published" : "from_hint_draft")} value={from === null ? "now" : "time"}
          options={[{ value: "now", label: say("from_now") }, { value: "time", label: say("from_time") }]} onChange={(next) => setFrom(next === "now" ? null : at)} />
        {from !== null && <TimeField label={say("from_at")} value={from} error={late} onChange={setFrom} />}
      </div>
    ),
    /** Nothing to publish. */
    unchanged: (terms: T) => published && from === null && equal(terms, edition.terms),
    finish: (id: string, terms: T): Edition<T> => ({
      ...edition, id, terms, from_ms: from ?? Date.now(),
      ...(appended && { version: (previous?.version ?? 0) + 1, until_ms: null }),
    }),
  }
}
