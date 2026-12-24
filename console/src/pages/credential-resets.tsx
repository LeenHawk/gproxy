import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import type { ResetOption } from "@/api/types"
import { useFormat } from "@/lib/format"
import { useLabel } from "@/lib/label"
import { accountPath, type Target } from "@/lib/login"
import { randomId } from "@/lib/profiles"
import { Button } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { ErrorText } from "@/ui/states"
import { toast } from "@/ui/toast"

/** Credits of the vendor that empty a used allowance. Each one is spent once. */
export function Resets({ target }: { target: Target }) {
  const { t } = useTranslation()
  const format = useFormat()
  const text = useLabel()
  const [chosen, setChosen] = useState<ResetOption | null>(null)
  const list = useAction(() => call("GET /operator/profiles/{name}/credentials/{id}/resets", { path: accountPath(target) }), [])
  const name = (option: ResetOption) => option.title ?? option.label ?? text(`resets.program_${option.program}`, option.program)
  return (
    <Section title={t("resets.title")} note={t("resets.note")}
      tools={<Button busy={list.isPending} onClick={() => list.mutate()}>{t("resets.list")}</Button>}>
      <ErrorText error={list.error} />
      {list.data && !list.data.options.length && <p>{t("resets.empty")}</p>}
      {list.data && list.data.options.length > 0 && <ul className="resets">
        {list.data.options.map((option) => (
          <li key={`${option.program} ${option.grant_id}`}>
            <div>
              <h3 lang={option.title || option.label ? "en" : undefined}>{name(option)}</h3>
              {option.description && <p lang="en">{option.description}</p>}
              <p className="hint">
                {[
                  option.available_count !== null && t("resets.available", { count: option.available_count }),
                  option.scope_labels.length > 0 && t("resets.scope", { list: option.scope_labels.join(", ") }),
                  option.expires_at_ms !== null && t("resets.expires", { time: format.dateTime(option.expires_at_ms) }),
                  option.next_available_at_ms !== null && t("resets.next", { time: format.dateTime(option.next_available_at_ms) }),
                ].filter(Boolean).join(" · ")}
              </p>
              {!option.usable && <p>{text(`resets.reason_${option.ineligible_reason}`, t("resets.reason_unavailable"))}</p>}
            </div>
            <Button disabled={!option.usable} onClick={() => setChosen(option)}>{t("resets.use")}</Button>
          </li>
        ))}
      </ul>}
      {chosen && <Redeem target={target} option={chosen} name={name(chosen)} onClose={() => {
        setChosen(null)
        list.mutate()
      }} />}
    </Section>
  )
}

function Redeem({ target, option, name, onClose }: { target: Target; option: ResetOption; name: string; onClose: () => void }) {
  const { t } = useTranslation()
  // One ID for this dialog: a repeated attempt cannot spend a second credit.
  const [request_id] = useState(randomId)
  const redeem = useAction(() => call("POST /operator/profiles/{name}/credentials/{id}/resets", {
    path: accountPath(target), body: { request_id, program: option.program, grant_id: option.grant_id },
  }), ["upstreams"])
  return (
    <Confirm title={t("resets.confirmTitle", { name })} action={t("resets.confirm")} onClose={onClose} run={async () => {
      const { outcome } = await redeem.mutateAsync()
      toast(t(`resets.outcome_${outcome}`), outcome === "reset" ? undefined : "fault")
    }}>
      <p>{t("resets.confirmBody", { id: target.credential })}</p>
      {option.scope_labels.length > 0 && <p>{t("resets.scope", { list: option.scope_labels.join(", ") })}</p>}
    </Confirm>
  )
}
