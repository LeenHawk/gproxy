import { createContext, use } from "react"
import type { Language } from "@/i18n"
import en from "./en.json"

// The texts of these forms load with them. Every language is checked against
// en.json by the compiler.

export type Key = keyof typeof en
type Texts = Record<Key, string>

const loaders: Record<Language, () => Promise<{ default: Texts }>> = {
  en: () => Promise.resolve({ default: en }),
  "zh-CN": () => import("./zh-CN.json"),
  "zh-TW": () => import("./zh-TW.json"),
  ru: () => import("./ru.json"),
}
const loaded = new Map<string, Promise<Texts>>()

/** The same promise for the same language, as `use` requires. */
export function loadTexts(language: string): Promise<Texts> {
  const load = loaders[language as Language] ?? loaders.en
  const texts = loaded.get(language) ?? load().then((module) => module.default, () => en)
  loaded.set(language, texts)
  return texts
}

export const TextContext = createContext<Texts>(en)

export function useText() {
  const texts = use(TextContext)
  return {
    say: (key: Key, values: Record<string, string | number> = {}) =>
      texts[key].replace(/{{(\w+)}}/g, (_, name: string) => String(values[name] ?? "")),
    /** For names from the gateway, which may be newer than this console. */
    word: (key: string, fallback: string) => (key in texts ? texts[key as Key] : fallback),
  }
}

export type Say = ReturnType<typeof useText>["say"]
