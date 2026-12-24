import { createStore, useStore } from "@/lib/store"
import { Status, type Tone } from "./status"

interface Message {
  id: number
  text: string
  tone: Tone
}

const messages = createStore<Message[]>([])
let next = 0

export function toast(text: string, tone: Tone = "clear") {
  const id = ++next
  messages.set([...messages.get(), { id, text, tone }])
  setTimeout(() => messages.set(messages.get().filter((message) => message.id !== id)), 6000)
}

export function Toasts() {
  return (
    <div className="toasts" role="status" aria-live="polite">
      {useStore(messages).map(({ id, text, tone }) => <p key={id}><Status tone={tone}>{text}</Status></p>)}
    </div>
  )
}
