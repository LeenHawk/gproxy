export const REPO_URL = "https://github.com/LeenHawk/gproxy"
export const DOCS_URL = "https://gproxy.leenhawk.com"
export const SPONSORS_URL = "https://github.com/sponsors/LeenHawk"

/** A documentation page in the console's language; English lives at the root. */
export function docsUrl(language: string, path: string) {
  return `${DOCS_URL}${language === "en" ? "" : `/${language.toLowerCase()}`}/${path}`
}
