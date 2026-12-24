import type { ReactNode } from "react"

export type Tone = "clear" | "caution" | "fault" | "idle"

const SHAPES: Record<Tone, ReactNode> = {
  clear: <circle cx="6" cy="6" r="4.5" />,
  caution: <path d="M6 0 12 6 6 12 0 6Z" />,
  fault: <path d="M6 .5 12 11.5H0Z" />,
  idle: <circle cx="6" cy="6" r="4" fill="none" strokeWidth="2" />,
}

export function Mark({ tone }: { tone: Tone }) {
  return <svg className={`mark ${tone}`} viewBox="0 0 12 12" width="11" height="11" aria-hidden>{SHAPES[tone]}</svg>
}

/** Shape, colour and words together. Colour is never the only sign. */
export function Status({ tone, children }: { tone: Tone; children: ReactNode }) {
  return <span className={`status ${tone}`}><Mark tone={tone} /><span>{children}</span></span>
}
