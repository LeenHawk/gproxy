import i18next from "i18next"
import { toast } from "@/ui/toast"
import { draft } from "./draft"
import { connectionEdits } from "./profiles"
import { to } from "./router"

// Settings wait in memory until they are saved to the draft. Publishing would
// leave them out without a word, so the review leads back to them first.

window.addEventListener("hashchange", () => {
  if (window.location.hash.split("?", 1)[0] !== "#/configuration/review") return
  const edits = connectionEdits.get()
  const open = draft.get()?.value.providers.find(({ id }) => Object.hasOwn(edits, id))
  if (!open) return
  window.history.replaceState(null, "", `#${to("providers", open.id)}?view=settings`)
  toast(i18next.t("connection.saveFirst", { name: open.name || open.id }), "caution")
  // Runs before the listener of `useRoute`, which then reads the new address.
}, { capture: true })

window.addEventListener("beforeunload", (event) => {
  if (Object.keys(connectionEdits.get()).length) event.preventDefault()
})
