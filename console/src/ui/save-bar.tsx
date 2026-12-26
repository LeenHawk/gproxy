import { useMutation } from "@tanstack/react-query"
import { useEffect, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Button } from "./controls"
import { ErrorText } from "./states"
import { announce, toast } from "./toast"

/** Below a page with changes that no dialog saves. */
export function SaveBar({ save, discard, blocked }: { save: () => Promise<void>; discard: () => void; blocked?: ReactNode }) {
  const { t } = useTranslation()
  const saving = useMutation({ mutationFn: save, onSuccess: () => toast(t("draft.saved")) })
  const label = t("draft.label")
  useEffect(() => announce(label), [label])
  return (
    <aside className="draft-bar" aria-label={label}>
      <div>
        <p>{label}</p>
        {blocked}
        <ErrorText error={saving.error} />
      </div>
      <Button variant="quiet" disabled={saving.isPending} onClick={discard}>{t("draft.discard")}</Button>
      <Button variant="primary" busy={saving.isPending} disabled={!!blocked} onClick={() => saving.mutate()}>{t("action.save")}</Button>
    </aside>
  )
}
