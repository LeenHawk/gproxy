import { X } from "lucide-react"
import { useTranslation } from "react-i18next"
import { createStore, useStore } from "@/lib/store"
import { Status, type Tone } from "./status"

interface Message {
  id: number
  text: string
  tone: Tone
  action?: Action
}

interface Action {
  label: string
  run: () => void
}

const messages = createStore<Message[]>([])
const spoken = createStore("")
let next = 0

const dismiss = (id: number) => messages.set(messages.get().filter((message) => message.id !== id))

/** Good news goes away by itself. Anything else stays until it is dismissed. */
export function toast(text: string, tone: Tone = "clear", action?: Action) {
  const id = ++next
  messages.set([...messages.get().filter((message) => message.text !== text), { id, text, tone, action }])
  if (tone === "clear") setTimeout(() => dismiss(id), 6000)
}

/** Tells a screen reader about a change away from the focus. */
export function announce(text: string) {
  spoken.set("")
  setTimeout(() => spoken.set(text), 100)
}

/** An open dialog renders this again, because everything behind it is inert. */
export function Toasts() {
  const { t } = useTranslation()
  const speech = useStore(spoken)
  return (
    <div className="toasts" role="status" aria-atomic="false">
      <span className="visually-hidden">{speech}</span>
      {useStore(messages).map(({ id, text, tone, action }) => (
        <div key={id}>
          <Status tone={tone}>{text}</Status>
          {action && <button type="button" className="link" onClick={() => { action.run(); dismiss(id) }}>{action.label}</button>}
          {tone !== "clear" && (
            <button type="button" className="icon-button" aria-label={t("action.close")} onClick={() => dismiss(id)}>
              <X size={16} aria-hidden />
            </button>
          )}
        </div>
      ))}
    </div>
  )
}
