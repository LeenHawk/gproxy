import { api } from "@/api/client"
/** How the host restarts itself: `re-exec`, `supervisor`, `relaunch` or `none`. */
export type RestartMode = { restart: string }
export const RESTART_KEY = ["restart"] as const
export const restartMode = () => api<RestartMode>("/admin/api/restart")
export const restartService = () => api<RestartMode>("/admin/api/restart", { method: "POST" })
