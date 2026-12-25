import { use } from "react"
import { useTranslation } from "react-i18next"
import type { Language } from "@/i18n"
import en from "./en.json"

// These texts load with the page. The compiler checks every language against
// en.json.

type Key = keyof typeof en
type Texts = Record<Key, string>

const loaders: Record<Language, () => Promise<{ default: Texts }>> = {
  en: () => Promise.resolve({ default: en }),
  "zh-CN": () => import("./zh-CN.json"),
  "zh-TW": () => import("./zh-TW.json"),
  ru: () => import("./ru.json"),
}
const loaded = new Map<string, Promise<Texts>>()

/** The same promise for the same language, as `use` requires. */
function load(language: string): Promise<Texts> {
  const known = loaded.get(language)
  if (known) return known
  const texts = (loaders[language as Language] ?? loaders.en)().then((module) => module.default, () => en)
  loaded.set(language, texts)
  return texts
}

/** Suspends until the language is loaded. */
export function useText() {
  const { i18n } = useTranslation()
  const texts = use(load(i18n.language))
  return (key: Key, values: Record<string, string> = {}) =>
    texts[key].replace(/{{(\w+)}}/g, (_, name: string) => values[name] ?? "")
}
