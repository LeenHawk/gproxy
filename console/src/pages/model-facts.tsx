import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import type { ModelFacts } from "@/api/types"
import { JsonField } from "@/ui/advanced"
import { Button } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { JsonTree } from "@/ui/json"
import { ErrorText, Loaded } from "@/ui/states"

type Facts = ModelFacts["own"]

/** Saved at once, because metadata is not part of the configuration. */
export function ModelFactsDialog({ provider, model, onClose }: { provider: string; model: string; onClose: () => void }) {
  const { t } = useTranslation()
  const facts = useQuery({
    queryKey: ["model-facts", provider, model],
    queryFn: ({ signal }) => call("GET /operator/models/metadata", { query: { provider, model }, signal }),
    staleTime: 0,
    gcTime: 0,
  })
  const [edited, setEdited] = useState<Facts>()
  const [unparsed, setUnparsed] = useState<string>()
  const save = useAction((own: Facts) => call("PUT /operator/models/metadata", { body: { provider, model, own } }), ["models", "model-facts"])
  const { busy, error, submit } = useSubmit(() => save.mutateAsync(edited ?? facts.data?.own ?? {}), onClose)
  return (
    <Dialog wide title={t("models.metadataOf", { name: model })} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy} disabled={!edited || unparsed !== undefined}>{t("action.save")}</Button>
    </>}>
      <Loaded result={facts} permission="view_configuration">
        {({ own, vendor }) => <>
          <JsonField object label={t("models.ownFacts")} hint={t("models.ownFactsHint")} value={edited ?? own} unparsed={unparsed}
            onChange={(value) => { setEdited(value as Facts); setUnparsed(undefined) }} onUnparsed={setUnparsed} />
          <h3 className="mt-5 mb-2 font-medium">{t("models.vendorFacts")}</h3>
          {Object.keys(vendor).length ? <JsonTree value={vendor} /> : <p className="hint">{t("models.noVendorFacts")}</p>}
        </>}
      </Loaded>
      <ErrorText error={error} />
    </Dialog>
  )
}
