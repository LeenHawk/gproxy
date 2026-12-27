import i18next from "i18next"
import { initReactI18next } from "react-i18next"
import en from "./en.json"

// To add a language: copy en.json, translate it, and list it here.
export const LANGUAGES = {
  en: "English",
  "zh-CN": "简体中文",
  "zh-TW": "繁體中文",
  ru: "Русский",
} as const
export type Language = keyof typeof LANGUAGES

declare module "i18next" {
  interface CustomTypeOptions {
    resources: { translation: typeof en }
  }
}

const KEY = "gyrcora.language"
const loaders: Record<Exclude<Language, "en">, () => Promise<{ default: object }>> = {
  "zh-CN": () => import("./zh-CN.json"),
  "zh-TW": () => import("./zh-TW.json"),
  ru: () => import("./ru.json"),
}

function detect(): Language {
  for (const tag of [localStorage.getItem(KEY), ...navigator.languages]) {
    if (!tag) continue
    if (tag in LANGUAGES) return tag as Language
    if (/^zh\b/i.test(tag)) return /hant|tw|hk|mo/i.test(tag) ? "zh-TW" : "zh-CN"
    const base = tag.split("-")[0] ?? ""
    if (base in LANGUAGES) return base as Language
  }
  return "en"
}

async function activate(language: Language) {
  if (language !== "en" && !i18next.hasResourceBundle(language, "translation")) {
    i18next.addResourceBundle(language, "translation", (await loaders[language]()).default)
  }
  await i18next.changeLanguage(language)
  document.documentElement.lang = language
}

export async function startI18n() {
  await i18next.use(initReactI18next).init({
    lng: "en",
    fallbackLng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  })
  await activate(detect())
}

export async function setLanguage(language: Language) {
  localStorage.setItem(KEY, language)
  await activate(language)
}
