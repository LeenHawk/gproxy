import { use } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import { findRoute, placesOf } from "@/lib/model-routes"
import { Link } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { loadTexts, say } from "./text"

interface Props {
  document: ConfigDocument
  provider: Provider
  name: string
  /** The name is about to change. */
  renaming?: boolean
}

/** Says that a model of a provider is part of a route. */
export function RouteNote({ document, provider, name, renaming }: Props) {
  const text = say(use(loadTexts(useTranslation().i18n.language)))
  const members = findRoute(document.providers, name)?.members
  if (!members) return null
  const place = placesOf(members)[members.findIndex((member) => member.provider === provider.id)]
  return (
    <span className="block text-xs text-muted-foreground [overflow-wrap:anywhere]">
      <Link to="/routes">{text("member", { name, place: place ? text("backup", { number: place }) : text("main") })}</Link>
      {renaming && members.length > 1 && <> {text("renaming")}</>}
    </span>
  )
}

/** Asks before a provider leaves a route. */
export function LeaveRoute({ provider, name, run, onClose }: Omit<Props, "document"> & { run: () => void; onClose: () => void }) {
  const text = say(use(loadTexts(useTranslation().i18n.language)))
  const title = text("leave", { name })
  return (
    <Confirm danger title={title} action={title} run={async () => run()} onClose={onClose}>
      <p>{text("leaveBody", { name, source: provider.name || provider.id })}</p>
    </Confirm>
  )
}
