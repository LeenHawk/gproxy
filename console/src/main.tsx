import "@fontsource-variable/sofia-sans/wght.css"
import "@fontsource-variable/sofia-sans-semi-condensed/wght.css"
import "@fontsource-variable/jetbrains-mono/wght.css"
import "./styles/tokens.css"
import "./styles/base.css"
import "./styles/shell.css"
import "./styles/parts.css"
import "./styles/charts.css"
import { QueryClientProvider } from "@tanstack/react-query"
import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import { queryClient } from "./api/queries"
import { App } from "./app"
import { startI18n } from "./i18n"

await startI18n()
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </StrictMode>,
)
