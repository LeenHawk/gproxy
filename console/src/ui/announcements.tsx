import { useQuery } from "@tanstack/react-query"
import { X } from "lucide-react"
import { Fragment, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { Announcement } from "@/api/types"
import { useFormat } from "@/lib/format"
import { createStore, useStore } from "@/lib/store"
import { IconButton } from "./controls"
import { Status, type Tone } from "./status"

const dismissed = createStore<string[]>([], "gyrcora.announcements.dismissed", localStorage)
const tones: Record<Announcement["severity"], Tone> = { info: "idle", warning: "caution", critical: "fault" }

export const useAnnouncements = () =>
  useQuery({
    queryKey: ["announcements"],
    queryFn: ({ signal }: { signal: AbortSignal }) => call("GET /operator/announcements", { signal }),
    staleTime: 5 * 60_000,
    retry: false,
  })

/** The notices that were not closed yet. A failed request shows nothing. */
export function AnnouncementBanner() {
  const { data } = useAnnouncements()
  const closed = useStore(dismissed)
  const open = data?.filter(({ id }) => !closed.includes(id)) ?? []
  if (!data || !open.length) return null
  const close = (id: string) => dismissed.set([...closed.filter((other) => data.some((notice) => notice.id === other)), id])
  return <AnnouncementList notices={open} onClose={close} />
}

export function AnnouncementList({ notices, onClose }: { notices: Announcement[]; onClose?: (id: string) => void }) {
  const { t } = useTranslation()
  return (
    <ul className="announcements" aria-label={t("maintenance.announcements")}>
      {notices.map((notice) => <li key={notice.id}><Notice notice={notice} onClose={onClose && (() => onClose(notice.id))} /></li>)}
    </ul>
  )
}

function Notice({ notice, onClose }: { notice: Announcement; onClose?: () => void }) {
  const { t, i18n } = useTranslation()
  const format = useFormat()
  const content = notice.content[i18n.language] ?? notice.content[i18n.language.split("-")[0]] ?? notice.content.en
  if (!content) return null
  const published = Date.parse(notice.published_at)
  return (
    <article>
      <header>
        <h3>{content.title}</h3>
        <Status tone={tones[notice.severity]}>{t(`maintenance.severity_${notice.severity}`)}</Status>
        {Number.isFinite(published) && <time dateTime={notice.published_at}>{format.minute(published)}</time>}
        {onClose && <IconButton icon={X} label={t("action.close")} onClick={onClose} />}
      </header>
      <Body text={content.body} />
    </article>
  )
}

type Block = { kind: "heading" | "quote" | "list" | "paragraph"; lines: string[] }

/** The feed uses headings, quotes, bullets, bold and code of Markdown and nothing else. */
function blocks(text: string): Block[] {
  const out: Block[] = []
  for (const line of text.replace(/\r\n?/g, "\n").split("\n").map((raw) => raw.trimEnd())) {
    if (!line.trim()) {
      out.push({ kind: "paragraph", lines: [] })
      continue
    }
    const [kind, value]: [Block["kind"], string] =
      /^#{1,6}\s/.test(line) ? ["heading", line.replace(/^#+\s+/, "")]
        : line.startsWith(">") ? ["quote", line.replace(/^>\s?/, "")]
          : /^\s*[-*]\s/.test(line) ? ["list", line.replace(/^\s*[-*]\s+/, "")]
            : ["paragraph", line.trim()]
    const last = out.at(-1)
    if (kind !== "heading" && last?.kind === kind) last.lines.push(value)
    else out.push({ kind, lines: [value] })
  }
  return out.filter(({ lines }) => lines.length)
}

const inline = (text: string): ReactNode =>
  text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part, index) => {
    if (/^\*\*[^*]+\*\*$/.test(part)) return <strong key={index}>{part.slice(2, -2)}</strong>
    if (/^`[^`]+`$/.test(part)) return <code key={index}>{part.slice(1, -1)}</code>
    return <Fragment key={index}>{part}</Fragment>
  })

function Body({ text }: { text: string }) {
  return (
    <div className="prose">
      {blocks(text).map(({ kind, lines }, index) => {
        switch (kind) {
          case "heading": return <h4 key={index}>{inline(lines[0])}</h4>
          case "quote": return <blockquote key={index}>{inline(lines.join(" "))}</blockquote>
          case "list": return <ul key={index}>{lines.map((line, item) => <li key={item}>{inline(line)}</li>)}</ul>
          case "paragraph": return <p key={index}>{inline(lines.join(" "))}</p>
        }
      })}
    </div>
  )
}
