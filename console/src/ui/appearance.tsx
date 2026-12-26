import { Check, Languages, Monitor, Moon, Sun } from "lucide-react"
import { DropdownMenu } from "radix-ui"
import { useTranslation } from "react-i18next"
import { LANGUAGES, setLanguage, type Language } from "@/i18n"
import { theme, THEMES, type Theme } from "@/lib/preferences"
import { useStore } from "@/lib/store"

const modes = { light: Sun, dark: Moon, system: Monitor }

export function Appearance() {
  const { t, i18n } = useTranslation()
  const chosen = useStore(theme)
  const Icon = modes[chosen]
  return (
    <div className="appearance">
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger className="icon-button" aria-label={t("account.language")} title={t("account.language")}>
          <Languages size={18} aria-hidden />
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content className="menu preference-menu" align="end" sideOffset={4} collisionPadding={8}>
            <DropdownMenu.RadioGroup value={i18n.language} onValueChange={(v) => void setLanguage(v as Language)}>
              {Object.entries(LANGUAGES).map(([id, label]) => (
                <DropdownMenu.RadioItem key={id} value={id} lang={id}>
                  {label}
                  <DropdownMenu.ItemIndicator className="chosen">
                    <Check size={15} aria-hidden />
                  </DropdownMenu.ItemIndicator>
                </DropdownMenu.RadioItem>
              ))}
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger className="icon-button" aria-label={t("account.theme")} title={t("account.theme")}>
          <Icon size={18} aria-hidden />
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content className="menu preference-menu" align="end" sideOffset={4} collisionPadding={8}>
            <DropdownMenu.RadioGroup value={chosen} onValueChange={(v) => theme.set(v as Theme)}>
              {THEMES.map((id) => {
                const Mode = modes[id]
                return (
                  <DropdownMenu.RadioItem key={id} value={id}>
                    <Mode size={16} aria-hidden />
                    {t(`theme.${id}`)}
                    <DropdownMenu.ItemIndicator className="chosen">
                      <Check size={15} aria-hidden />
                    </DropdownMenu.ItemIndicator>
                  </DropdownMenu.RadioItem>
                )
              })}
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
    </div>
  )
}
