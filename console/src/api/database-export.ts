import { invoke } from "@tauri-apps/api/core"

type DatabaseExport = { status: "saved" | "cancelled" | "staged"; name: string; path: string | null }

/** What the Android shell exposes as `window.GproxyFiles` (see `GproxyFiles.kt`). */
type AndroidFiles = { saveFile?(name: string, mime: string, path: string): void }

/**
 * Copy the application's whole database to a file the person chooses.
 *
 * The desktop window and OpenHarmony show their save dialog from the shell and
 * answer when it is done. Android stages the copy in private storage and its
 * shell opens the system picker, which reports its own result.
 */
export async function exportDatabase(): Promise<DatabaseExport["status"]> {
  const result = await invoke<DatabaseExport>("desktop_instance_export_database")
  if (result.status !== "staged" || !result.path) return result.status
  const android = (window as { GproxyFiles?: AndroidFiles }).GproxyFiles
  if (!android?.saveFile) throw new Error("This application cannot save files")
  android.saveFile(result.name, "application/octet-stream", result.path)
  return "staged"
}
