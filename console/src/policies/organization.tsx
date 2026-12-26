import { useQuery } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import { equal } from "@/lib/document"
import { useDraft, type Edit } from "@/lib/draft"
import { asDocument, fromDocument, ownDraft } from "@/lib/own-rules"
import { useStore } from "@/lib/store"
import { Button } from "@/ui/controls"
import { ErrorText, Loaded } from "@/ui/states"
import { toast } from "@/ui/toast"
import { Delegations } from "./delegations"
import { AllLimits } from "./limits"
import { Management, Permissions } from "./permissions"
import { Selections } from "./selections"
import { useText } from "./text"

/** What the platform sets for one organization. */
export function PlatformRules({ id }: { id: string }) {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  const props = { document, edit, within: { id } }
  return (
    <fieldset className="plain policies" disabled={readOnly}>
      <AllLimits {...props} />
      <Permissions {...props} />
      <Management {...props} />
      <Delegations {...props} />
    </fieldset>
  )
}

/** What the platform sets for one user. */
export function UserRules({ id }: { id: string }) {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  const groups = document.accounting.rules.groups.users.filter(({ members }) => members.includes(id)).map((group) => group.id)
  const props = { document, edit, within: { id, groups } }
  return (
    <fieldset className="plain policies" disabled={readOnly}>
      <AllLimits {...props} />
      <Permissions {...props} />
      <Management {...props} />
    </fieldset>
  )
}

/** What the administrators of an organization set themselves. */
export function OwnRules({ id }: { id: string }) {
  const { t } = useTranslation()
  const { say } = useText()
  const result = useQuery({
    queryKey: ["account-rules", id],
    queryFn: async ({ signal }) => {
      const [rules, choices] = await Promise.all([
        call("GET /account/rules", { organization: id, signal }), call("GET /account/choices", { organization: id, signal }),
      ])
      return { rules, choices }
    },
  })
  const stored = useStore(ownDraft)
  const current = stored?.organization === id ? stored : null
  const publish = useAction(({ base, value }: NonNullable<typeof current>) =>
    call("PUT /account/rules", { organization: id, body: { expected_revision: base.revision, value } }), ["account-rules"])
  return (
    <Loaded result={result} rows={8}>
      {({ rules, choices }) => {
        const base = current?.base ?? rules
        const value = current?.value ?? rules.value
        const document = asDocument(value, choices)
        const edit: Edit = (change) => {
          const latest = ownDraft.get()?.organization === id ? ownDraft.get()!.value : base.value
          const next = fromDocument(change(asDocument(latest, choices)), base.value)
          ownDraft.set(equal(next, base.value) ? null : { organization: id, base, value: next })
        }
        const within = { id, own: choices }
        const props = { document, edit, within }
        if (!choices.rules.length && !choices.management.length) return <p className="hint">{say("own_nothing")}</p>
        return (
          <>
            <div className="policies">
              {value.limits && <AllLimits {...props} />}
              {value.permissions && <Permissions {...props} />}
              {value.management && <Management {...props} />}
              {value.rewrites && <Selections {...props} kind="rewrites" />}
              {value.strategies && <Selections {...props} kind="strategies" />}
            </div>
            <ErrorText error={publish.error} />
            {current && <aside className="draft-bar" aria-label={t("draft.label")}>
              <p>{t("draft.label")}</p>
              <Button variant="quiet" onClick={() => {
                ownDraft.set(null)
                publish.reset()
                void result.refetch()
              }}>{t("draft.discard")}</Button>
              <Button variant="primary" busy={publish.isPending} onClick={() => publish.mutate(current, {
                onSuccess: () => {
                  ownDraft.set(null)
                  toast(say("own_published"))
                },
              })}>{say("own_publish")}</Button>
            </aside>}
          </>
        )
      }}
    </Loaded>
  )
}
