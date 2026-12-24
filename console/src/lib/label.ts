import { useTranslation } from "react-i18next"

/** Text for a name that comes from the gateway and may be newer than this console. */
export function useLabel() {
  const { t, i18n } = useTranslation()
  return (key: string, fallback: string) => (i18n.exists(key) ? t(key as "action.save") : fallback)
}

/** `api_version` reads as `Api version` until it has a text of its own. */
export const spoken = (name: string) => name.charAt(0).toUpperCase() + name.slice(1).replaceAll("_", " ")
