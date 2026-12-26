import { connectionEdits } from "./profiles"

// Settings of a connection wait in memory until they are saved.
window.addEventListener("beforeunload", (event) => {
  if (Object.keys(connectionEdits.get()).length) event.preventDefault()
})
