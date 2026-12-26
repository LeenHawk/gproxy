import { X } from "lucide-react"
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { saving } from "@/lib/draft"
import { Button, CopyButton, IconButton } from "./controls"
import { ErrorText } from "./states"
import { Toasts } from "./toast"

interface DialogProps {
  title: string
  onClose: () => void
  children: ReactNode
  footer?: ReactNode
  /** Makes the dialog a form. Enter submits it. */
  onSubmit?: () => void
  /** Closing would lose something that cannot be shown again. */
  sticky?: boolean
  wide?: boolean
  /** Asks before something happens. The body is read out together with the title. */
  alert?: boolean
}

const FIRST_FIELD = '.dialog-body :is(input:not([type="radio"]:not(:checked)), select, textarea, button[aria-haspopup="dialog"]):not(:disabled)'

/** Mount it to open it. The native element traps focus and restores it. */
export function Dialog({ title, onClose, children, footer, onSubmit, sticky, wide, alert }: DialogProps) {
  const { t } = useTranslation()
  const ref = useRef<HTMLDialogElement>(null)
  const heading = useId()
  const body = useId()
  useEffect(() => {
    const dialog = ref.current
    const opener = document.activeElement
    dialog?.showModal()
    dialog?.querySelector<HTMLElement>(FIRST_FIELD)?.focus()
    return () => {
      dialog?.close()
      const back = opener !== document.body && opener?.isConnected ? opener : document.querySelector("main h1")
      if (back instanceof HTMLElement) back.focus()
    }
  }, [])
  const submit = (event: FormEvent) => {
    event.preventDefault()
    onSubmit?.()
    requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus())
  }
  const content = (
    <>
      <header>
        <h2 id={heading}>{title}</h2>
        {!sticky && <IconButton icon={X} label={t("action.close")} onClick={onClose} />}
      </header>
      <div id={body} className="dialog-body">{children}</div>
      {footer && <footer>{footer}</footer>}
    </>
  )
  return (
    <dialog
      ref={ref}
      className={wide ? "wide" : undefined}
      role={alert ? "alertdialog" : undefined}
      aria-labelledby={heading}
      aria-describedby={alert ? body : undefined}
      onCancel={(event) => {
        // React also sends a nested dialog's Escape to its ancestors.
        event.stopPropagation()
        event.preventDefault()
        if (!sticky) onClose()
      }}
      // Browsers close a dialog on a second Escape without asking.
      onClose={(event) => {
        event.stopPropagation()
        // The close event is queued. React Strict Mode may have already
        // remounted and reopened this dialog by the time it arrives.
        if (event.currentTarget.open) return
        if (sticky) event.currentTarget.showModal()
        else onClose()
      }}
    >
      {onSubmit ? <form onSubmit={submit}>{content}</form> : <div>{content}</div>}
      <Toasts />
    </dialog>
  )
}

interface ConfirmProps {
  title: string
  /** What happens, and what stops working. */
  children: ReactNode
  action: string
  danger?: boolean
  run: () => unknown
  onClose: () => void
}

export function Confirm({ title, children, action, danger, run, onClose }: ConfirmProps) {
  const { t } = useTranslation()
  const { busy, error, submit } = useSubmit(run, onClose)
  return (
    <Dialog
      alert
      title={title}
      onClose={onClose}
      onSubmit={submit}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant={danger ? "danger" : "primary"} busy={busy}>{action}</Button>
      </>}
    >
      <div className="prose">{children}</div>
      <ErrorText error={error} />
    </Dialog>
  )
}

/** Run a request from a dialog and save what it edited. The dialog stays open on an error. */
export function useSubmit(run: () => unknown, done: () => void) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const submit = async () => {
    setBusy(true)
    setError(null)
    try {
      await saving(run)
      done()
    } catch (reason) {
      setError(reason)
    }
    setBusy(false)
  }
  return { busy, error, submit: () => void submit() }
}

export function SecretDialog({ title, note, secret, onClose }: {
  title: string
  note?: string
  secret: string
  onClose: () => void
}) {
  const { t } = useTranslation()
  return (
    <Dialog title={title} sticky onClose={onClose} footer={<>
      <CopyButton value={secret} label={t("copy.action")} />
      <Button variant="primary" onClick={onClose}>{t(note ? "action.stored" : "action.close")}</Button>
    </>}>
      {note && <p>{note}</p>}
      <output className="secret">{secret}</output>
    </Dialog>
  )
}
