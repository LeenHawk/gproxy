import { useState } from "react"
import { useTranslation } from "react-i18next"
import { advanced } from "@/lib/advanced"
import { useStore } from "@/lib/store"
import { Button, Field, Toggle } from "./controls"
import { Status } from "./status"

export function AdvancedToggle() {
  const { t } = useTranslation()
  return <Toggle label={t("advanced.mode")} checked={useStore(advanced)} onChange={advanced.set} />
}

/** JSON of a whole object. Nothing is passed on before it can be read. */
export function JsonField({ label, hint, value, onApply }: {
  label: string
  hint?: string
  value: unknown
  onApply: (value: Record<string, unknown>) => void
}) {
  const { t } = useTranslation()
  const stored = JSON.stringify(value, null, 2)
  const [typed, setTyped] = useState<string | null>(null)
  const [error, setError] = useState<string>()
  const text = typed ?? stored
  const reset = () => {
    setTyped(null)
    setError(undefined)
  }
  const apply = () => {
    try {
      const parsed: unknown = JSON.parse(text)
      if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) throw new Error("{ … }")
      onApply(parsed as Record<string, unknown>)
      reset()
    } catch (reason) {
      setError(t("document.syntax", { reason: (reason as Error).message }))
    }
  }
  return (
    <div className="editor-small">
      <Field label={label} hint={hint} error={error}>
        {(field) => <textarea {...field} className="code" rows={Math.min(18, Math.max(5, text.split("\n").length + 1))} spellCheck={false} autoCapitalize="none"
          value={text} onChange={(event) => setTyped(event.target.value)} />}
      </Field>
      {text !== stored && <div className="actions">
        <Button onClick={apply}>{t("advanced.apply")}</Button>
        <Button variant="quiet" onClick={reset}>{t("document.reset")}</Button>
        <Status tone="caution">{t("advanced.pending")}</Status>
      </div>}
    </div>
  )
}
