//! The cell shapes every table here repeats.

import { useQuery } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"
import { Badge } from "@/components/ui/badge"
import { formatInstant } from "@/lib/format"

export function BoolCell({ value }: { value: boolean }) {
  const { t } = useTranslation()
  return <Badge variant={value ? "success" : "outline"}>{value ? t("values.yes") : t("values.no")}</Badge>
}

export function InstantCell({ value }: { value: number | null }) {
  const { i18n } = useTranslation()
  return <span className="whitespace-nowrap text-xs">{formatInstant(value, i18n.language) ?? "—"}</span>
}

/** A nullable string column: the dash is the answer, not a missing render. */
export function MaybeCell({ value, mono }: { value: string | null; mono?: boolean }) {
  if (value === null || value === "") return <span className="text-muted-foreground">—</span>
  return <span className={mono ? "font-mono text-xs" : undefined}>{value}</span>
}

/**
 * A nullable reference column: the referenced row's name, fetched once per id
 * and shared through the query cache; the raw id when the row can't be read.
 */
export function RefCell<D>({ id, family, name }: { id: string | null; family: { path: string; get: (id: string) => Promise<D> }; name: (row: D) => string }) {
  const row = useQuery({ queryKey: ["admin", family.path, "ref", id], queryFn: () => family.get(id!), enabled: !!id, retry: false, staleTime: 60_000 })
  if (!id) return <MaybeCell value={null} />
  const label = row.data ? name(row.data) : null
  return label ? <span>{label}</span> : <MaybeCell value={id} mono />
}
