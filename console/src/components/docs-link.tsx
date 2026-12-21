//! The link that stands beside a field label in place of an explanation: it
//! opens the documentation page that covers the field.

import { ExternalLinkIcon } from "lucide-react"
import { useTranslation } from "react-i18next"
import { docsUrl } from "@/lib/project-links"

export function DocsLink({ path }: { path: string }) {
  const { t, i18n } = useTranslation()
  return <a href={docsUrl(i18n.language, path)} target="_blank" rel="noopener noreferrer" aria-label={t("form.docs")} title={t("form.docs")} className="text-muted-foreground hover:text-foreground"><ExternalLinkIcon className="size-3.5" aria-hidden /></a>
}
