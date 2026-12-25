import { useTranslation } from "react-i18next"
import type { ReactNode } from "react"
import { ApiError } from "@/api/client"
import { Button } from "./controls"
import { Status } from "./status"

/** Operator rights as named in the management policy. */
export type Permission =
  | "view_configuration" | "manage_configuration" | "manage_providers" | "manage_credentials" | "manage_keys"
  | "manage_users" | "manage_organizations" | "manage_members" | "view_logs" | "view_log_bodies"
  | "view_usage" | "view_billing" | "view_costs"

function useErrorText() {
  const { t } = useTranslation()
  return (error: unknown): string => {
    if (!(error instanceof ApiError)) return t("error.unexpected", { reason: String(error) })
    switch (error.kind) {
      case "invalid":
        return error.field
          ? t("error.invalidField", { field: error.field, reason: error.reason })
          : t("error.invalid", { reason: error.reason })
      case "conflict": return t("error.conflict", { reason: error.reason })
      case "unexpected": return t("error.unexpected", { reason: error.reason || String(error.status) })
      default: return t(`error.${error.kind}`)
    }
  }
}

export function ErrorText({ error }: { error: unknown }) {
  const text = useErrorText()
  return error ? <p role="alert" className="error-text"><Status tone="fault">{text(error)}</Status></p> : null
}

export function ErrorState({ error, retry, permission }: { error: unknown; retry?: () => void; permission?: Permission }) {
  const { t } = useTranslation()
  const text = useErrorText()
  if (error instanceof ApiError && error.kind === "forbidden") {
    return (
      <div className="state" role="alert">
        <p className="state-title">{t("error.forbiddenTitle")}</p>
        <p>{t("error.forbiddenBody")} {permission && <code>{permission}</code>}</p>
      </div>
    )
  }
  return (
    <div className="state" role="alert">
      <p className="state-title">{t("error.loadTitle")}</p>
      <p>{text(error)}</p>
      {retry && <Button onClick={retry}>{t("action.retry")}</Button>}
    </div>
  )
}

export function Empty({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="state">
      <p className="state-title">{title}</p>
      {children && <div>{children}</div>}
      {action}
    </div>
  )
}

export function Loading({ rows = 4 }: { rows?: number }) {
  const { t } = useTranslation()
  return (
    <div className="loading" role="status">
      <span className="visually-hidden">{t("state.loading")}</span>
      {Array.from({ length: rows }, (_, i) => <i key={i} />)}
    </div>
  )
}

interface Result<T> {
  data: T | undefined
  error: Error | null
  refetch: () => unknown
}

/** Keeps showing loaded data if a later refresh fails. */
export function Loaded<T>({ result, permission, rows, children }: {
  result: Result<T>
  permission?: Permission
  rows?: number
  children: (data: T) => ReactNode
}) {
  if (result.data !== undefined) {
    return <>{result.error && <ErrorText error={result.error} />}{children(result.data)}</>
  }
  if (result.error) return <ErrorState error={result.error} permission={permission} retry={() => void result.refetch()} />
  return <Loading rows={rows} />
}
