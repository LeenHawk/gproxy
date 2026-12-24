import { Suspense, use } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Loading } from "@/ui/states"
import { Limits } from "./limits"
import { Management, Permissions } from "./permissions"
import { Prices } from "./prices"
import { Rewrites } from "./rewrites"
import { loadTexts, TextContext } from "./text"
import "./policies.css"

interface Props { document: ConfigDocument; edit: Edit }

/** Forms for who may call what, how much, with which changes and at which price. */
export function PolicySections(props: Props) {
  const { i18n } = useTranslation()
  return <Suspense fallback={<Loading rows={8} />}><Sections {...props} language={i18n.language} /></Suspense>
}

function Sections({ language, ...props }: Props & { language: string }) {
  return (
    <TextContext value={use(loadTexts(language))}>
      <div className="policies">
        <Permissions {...props} />
        <Management {...props} />
        <Limits {...props} />
        <Rewrites {...props} />
        <Prices {...props} />
      </div>
    </TextContext>
  )
}
