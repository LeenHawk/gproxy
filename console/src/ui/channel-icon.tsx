import { Blocks, Factory, PenTool } from "lucide-react"
import { cn } from "@/lib/utils"
import alibabacloud from "@lobehub/icons-static-svg/icons/alibabacloud-color.svg"
import antigravity from "@lobehub/icons-static-svg/icons/antigravity-color.svg"
import azure from "@lobehub/icons-static-svg/icons/azure-color.svg"
import bedrock from "@lobehub/icons-static-svg/icons/bedrock-color.svg"
import claude from "@lobehub/icons-static-svg/icons/claude-color.svg"
import claudecode from "@lobehub/icons-static-svg/icons/claudecode-color.svg"
import cline from "@lobehub/icons-static-svg/icons/cline.svg"
import cloudflare from "@lobehub/icons-static-svg/icons/cloudflare-color.svg"
import codex from "@lobehub/icons-static-svg/icons/codex-color.svg"
import commandcode from "@lobehub/icons-static-svg/icons/commandcode.svg"
import deepseek from "@lobehub/icons-static-svg/icons/deepseek-color.svg"
import devin from "@lobehub/icons-static-svg/icons/devin-color.svg"
import gemini from "@lobehub/icons-static-svg/icons/gemini-color.svg"
import geminicli from "@lobehub/icons-static-svg/icons/geminicli-color.svg"
import githubcopilot from "@lobehub/icons-static-svg/icons/githubcopilot.svg"
import google from "@lobehub/icons-static-svg/icons/google-color.svg"
import grok from "@lobehub/icons-static-svg/icons/grok.svg"
import kimi from "@lobehub/icons-static-svg/icons/kimi-color.svg"
import kiro from "@lobehub/icons-static-svg/icons/kiro-color.svg"
import minimax from "@lobehub/icons-static-svg/icons/minimax-color.svg"
import nvidia from "@lobehub/icons-static-svg/icons/nvidia-color.svg"
import openai from "@lobehub/icons-static-svg/icons/openai.svg"
import opencode from "@lobehub/icons-static-svg/icons/opencode.svg"
import openrouter from "@lobehub/icons-static-svg/icons/openrouter.svg"
import tencentcloud from "@lobehub/icons-static-svg/icons/tencentcloud-color.svg"
import trae from "@lobehub/icons-static-svg/icons/trae-color.svg"
import vercel from "@lobehub/icons-static-svg/icons/vercel.svg"
import vertexai from "@lobehub/icons-static-svg/icons/vertexai-color.svg"
import volcengine from "@lobehub/icons-static-svg/icons/volcengine-color.svg"
import workbuddy from "@lobehub/icons-static-svg/icons/workbuddy-color.svg"
import xai from "@lobehub/icons-static-svg/icons/xai.svg"
import zhipu from "@lobehub/icons-static-svg/icons/zhipu-color.svg"

// Only include assets used in the channel catalog. The app loads these offline.
const marks = new Map<string, string>([
  ["aistudio", google],
  ["antigravity", antigravity],
  ["aws_bedrock", bedrock],
  ["azure", azure],
  ["claudeapi", claude],
  ["claudecode", claudecode],
  ["claudeweb", claude],
  ["cline", cline],
  ["cloudflare_ai_gateway", cloudflare],
  ["codex", codex],
  ["commandcode", commandcode],
  ["copilotcli", githubcopilot],
  ["dashscope", alibabacloud],
  ["deepseek", deepseek],
  ["devin", devin],
  ["geminicli", geminicli],
  ["glm", zhipu],
  ["glmcode", zhipu],
  ["google_ai_plan", gemini],
  ["grokbuild", grok],
  ["kimi", kimi],
  ["kiro", kiro],
  ["minimax", minimax],
  ["nvidia", nvidia],
  ["openai", openai],
  ["opencodego", opencode],
  ["opencodezen", opencode],
  ["openrouter", openrouter],
  ["orcaterm", tencentcloud],
  ["playground", google],
  ["trae", trae],
  ["vercel", vercel],
  ["vertex", vertexai],
  ["vertexexpress", vertexai],
  ["volcengine_agent", volcengine],
  ["volcengine_coding", volcengine],
  ["workbuddy", workbuddy],
  ["xai", xai],
])

const monochrome = new Set(["cline", "commandcode", "copilotcli", "grokbuild", "openai", "opencodego", "opencodezen", "openrouter", "vercel", "xai"])

export function ChannelIcon({ id, size = 22, className }: { id: string; size?: number; className?: string }) {
  const src = marks.get(id)
  if (!src) {
    const Icon = id === "factory" ? Factory : id === "opendesign" ? PenTool : Blocks
    return <Icon aria-hidden size={size} className={cn("shrink-0", className)} />
  }
  return (
    <img
      src={src}
      alt=""
      width={size}
      height={size}
      className={cn("block shrink-0 object-contain", monochrome.has(id) && "dark:invert", className)}
    />
  )
}
