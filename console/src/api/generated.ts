// Generated from the Rust handlers by `pnpm generate:api`. Do not edit.

export const API_PREFIX = "/admin/api"
export const ORGANIZATION_HEADER = "gpmux-organization"

/** Requests by method and path below the prefix. */
export interface Api {
  "GET /account": { organization: true; status: 200; response: AccountView }
  "GET /account/offers": { organization: true; status: 200; response: Offers }
  "GET /account/rules": { organization: true; status: 200; response: Versioned<OrganizationRules> }
  "PUT /account/rules": { organization: true; body: Publish<OrganizationRules>; status: 200; response: number }
  "POST /billing/stats": { organization: true; body: BillingReport; status: 200; response: Array<BillingStats> }
  "GET /config": { organization: true; status: 200; response: Versioned<ConfigDocument> }
  "PUT /config": { organization: true; body: Publish<ConfigDocument>; status: 200; response: number }
  "GET /config/history": { organization: true; query: ListRevisions; status: 200; response: Page<ConfigRevision> }
  "GET /config/history/{revision}": { organization: true; path: { revision: number }; status: 200; response: Versioned<ConfigDocument> }
  "POST /config/preview": { organization: true; body: Versioned<ConfigDocument>; status: 200; response: ConfigPreview }
  "POST /config/refresh": { organization: true; status: 200; response: number }
  "POST /config/rollback": { organization: true; body: Rollback; status: 200; response: number }
  "GET /config/status": { organization: true; status: 200; response: ConfigStatus }
  "GET /keys": { organization: true; query: ListKeys; status: 200; response: Page<Key> }
  "POST /keys": { organization: true; body: KeySettings; status: 200; response: IssuedKey }
  "DELETE /keys/{id}": { organization: true; path: { id: string }; query: KeyOwner; status: 204; response: void }
  "PUT /keys/{id}": { organization: true; path: { id: string }; query: KeyOwner; body: ReplaceKey; status: 204; response: void }
  "POST /keys/{id}/rotate": { organization: true; path: { id: string }; status: 200; response: RotatedKey }
  "GET /operator/billing/pending": { query: PendingFilter; status: 200; response: Array<LedgerUnit> }
  "GET /operator/channels": { status: 200; response: Array<ChannelInfo> }
  "GET /operator/credentials": { status: 200; response: Array<CredentialView> }
  "POST /operator/credentials": { body: CreateCredential; status: 201; response: CredentialVersion }
  "DELETE /operator/credentials/{id}": { path: { id: string }; status: 204; response: void }
  "PUT /operator/credentials/{id}": { path: { id: string }; body: RotateCredential; status: 200; response: CredentialVersion }
  "PUT /operator/credentials/{id}/enabled": { path: { id: string }; body: SetEnabled; status: 200; response: CredentialVersion }
  "GET /operator/cycles": { query: CyclesPage; status: 200; response: Array<AllowanceCycle> }
  "POST /operator/login": { body: SignInPassword; status: 200; response: Session }
  "POST /operator/logout": { status: 204; response: void }
  "GET /operator/logs": { query: LogFilter; status: 200; response: Array<LogEntry> }
  "GET /operator/logs/{id}": { path: { id: string }; status: 200; response: LogDetail }
  "GET /operator/logs/{id}/bodies/{direction}": { path: { id: string; direction: Direction }; query: BodyTurn; status: 200; response: LogBody }
  "GET /operator/models": { status: 200; response: Array<ModelSummary> }
  "GET /operator/models/metadata": { query: ModelQuery; status: 200; response: ModelFacts }
  "PUT /operator/models/metadata": { body: SetModelFacts; status: 204; response: void }
  "GET /operator/oauth/clients": { status: 200; response: OAuthClients }
  "POST /operator/oauth/clients": { body: CreateOAuthClient; status: 201; response: IssuedOAuthClient }
  "DELETE /operator/oauth/clients/{id}": { path: { id: string }; status: 204; response: void }
  "PUT /operator/oauth/clients/{id}": { path: { id: string }; body: OAuthClientSettings; status: 200; response: OAuthClient }
  "PUT /operator/oauth/clients/{id}/enabled": { path: { id: string }; body: SetEnabled; status: 204; response: void }
  "POST /operator/oauth/clients/{id}/revoke": { path: { id: string }; status: 204; response: void }
  "POST /operator/oauth/clients/{id}/secret": { path: { id: string }; status: 200; response: IssuedOAuthClient }
  "GET /operator/profiles": { status: 200; response: Array<ProfileView> }
  "POST /operator/profiles": { body: SaveProfile; status: 201; response: ProfileView }
  "POST /operator/profiles/{name}/credentials/{id}/finish": { path: { name: string; id: string }; body: FinishLogin; status: 200; response: LoginProgress }
  "POST /operator/profiles/{name}/credentials/{id}/login": { path: { name: string; id: string }; body: StartLogin; status: 200; response: LoginStarted }
  "GET /operator/profiles/{name}/credentials/{id}/models": { path: { name: string; id: string }; query: VendorModelsPage; status: 200; response: VendorModels }
  "PUT /operator/profiles/{name}/credentials/{id}/paid-usage": { path: { name: string; id: string }; body: SetPaidUsage; status: 204; response: void }
  "POST /operator/profiles/{name}/credentials/{id}/quota": { path: { name: string; id: string }; status: 200; response: QuotaSnapshot }
  "GET /operator/profiles/{name}/credentials/{id}/resets": { path: { name: string; id: string }; status: 200; response: Resets }
  "POST /operator/profiles/{name}/credentials/{id}/resets": { path: { name: string; id: string }; body: Redeem; status: 200; response: Redeemed }
  "POST /operator/proxies": { body: SaveProxy; status: 201; response: ProxyRef }
  "POST /operator/routing": { body: OperationRouting; status: 200; response: Array<OperationRouteRow> }
  "GET /operator/setup": { status: 200; response: boolean }
  "POST /operator/setup": { body: NewPassword; status: 200; response: Session }
  "GET /operator/upstreams": { status: 200; response: Array<Upstream> }
  "GET /operator/usage": { query: UsageFilter; status: 200; response: Array<UsageRecord> }
  "GET /operator/users": { status: 200; response: Array<ConsoleUser> }
  "POST /operator/users": { body: SignInPassword; status: 201; response: void }
  "PUT /operator/users/{id}/enabled": { path: { id: string }; body: SetEnabled; status: 204; response: void }
  "PUT /operator/users/{id}/password": { path: { id: string }; body: NewPassword; status: 204; response: void }
  "GET /organizations": { organization: true; query: ListOrganizations; status: 200; response: Page<Organization> }
  "POST /organizations": { organization: true; body: CreateOrganization; status: 201; response: void }
  "PUT /organizations/{id}/enabled": { organization: true; path: { id: string }; body: boolean; status: 204; response: void }
  "GET /organizations/{id}/members": { organization: true; path: { id: string }; status: 200; response: Array<Member> }
  "DELETE /organizations/{id}/members/{user_id}": { organization: true; path: { id: string; user_id: string }; status: 204; response: void }
  "PUT /organizations/{id}/members/{user_id}": { organization: true; path: { id: string; user_id: string }; body: Role; status: 204; response: void }
  "PUT /organizations/{id}/name": { organization: true; path: { id: string }; body: string; status: 204; response: void }
  "POST /policy/trial": { organization: true; body: TrialRequest; status: 200; response: TrialReport }
  "GET /providers": { organization: true; query: ListProviders; status: 200; response: Page<ProviderSummary> }
}

/** What each channel accepts. `config` is a profile's `channel_config`. */
export interface Channels {
  /** Google AI Studio */
  "aistudio": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way. */
      "enable_gemini_magic_tool_delivery"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Antigravity (Code Assist) */
  "antigravity": {
    base_url: string | undefined
    config: {
      /** Google OAuth authorization endpoint for the browser step. */
      "authorize_url"?: string
      /** Google OAuth token endpoint used by the code exchange and by refresh. */
      "token_url"?: string
      /** Static headers added to every Code Assist request. */
      "headers"?: Record<string, string>
      /** Hub agent to present as: custom_agent (default; the client's system prompt in <System Prompt> tags, no Antigravity identity) or antigravity (the built-in agent with Antigravity's identity block). User turns get <USER_REQUEST> tags either way. */
      "agent_kind"?: "custom_agent" | "antigravity"
      /** Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way. */
      "enable_gemini_magic_tool_delivery"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "refresh_token": string
        "access_token"?: string
        "project_id"?: string
      }
    }
  }
  /** AWS Bedrock */
  "aws_bedrock": {
    base_url: string | undefined
    config: {
      /** AWS region for both Bedrock planes and for the SigV4 credential scope; defaults to us-east-1. */
      "region"?: string
      /** Origin replacing bedrock.{region}.amazonaws.com, which serves the foundation-model directory. */
      "control_base_url"?: string
      /** The anthropic_version written into every Anthropic request body; defaults to 2026-10-21. */
      "anthropic_version"?: string
      /** Turn a client's magic cache string in an Anthropic model's body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Turn a client's magic cache string in a Chat Completions body (non-Anthropic models) into prompt_cache_breakpoint. */
      "enable_openai_magic_cache"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key" | "aws_access_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
      "aws_access_key": {
        "access_key_id": string
        "secret_access_key": string
        "session_token"?: string
      }
    }
  }
  /** Microsoft Azure */
  "azure": {
    base_url: string | undefined
    config: {
      /** Azure OpenAI resource name; the origin becomes https://{resource}.openai.azure.com. Required unless the provider has a base_url. */
      "resource"?: string
      /** api-version query value. Optional on the v1 surface; required when `deployment` is set. */
      "api_version"?: string
      /** Deployment name. Set it to address the deployment-scoped layout /openai/deployments/{deployment}/... instead of the version-less v1 surface. */
      "deployment"?: string
      /** Turn a client's magic cache string in a Claude-dialect body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Turn a client's magic cache string in an OpenAI Chat or Responses body into prompt_cache_breakpoint. */
      "enable_openai_magic_cache"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Claude API (Anthropic) */
  "claudeapi": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Turn a client's magic cache string in a Messages or count_tokens body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Server-side fallback for Messages requests that name none: off (default), default, or models. */
      "fallback_mode"?: "off" | "default" | "models"
      /** The chain fallback_mode `models` installs; at most three are sent. */
      "fallback_models"?: string[]
      /** Origin of the organization cost report when it differs from base_url. */
      "quota_base_url"?: string
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key" | "federation"
    credentials: {
      "api_key": {
        "api_key": string
        "workspace_id"?: string
        "quota_api_key"?: string
      }
      "federation": {
        "federation_rule_id": string
        "organization_id": string
        "service_account_id"?: string
        "workspace_id"?: string
        "issuer": string
        "subject"?: string
        "audience"?: string
        "key_id": string
        "private_key": string
        "quota_api_key"?: string
      }
    }
  }
  /** Claude Code (Claude.ai) */
  "claudecode": {
    base_url: string | undefined
    config: {
      /** OAuth authorization endpoint for the browser step. */
      "authorize_url"?: string
      /** OAuth token endpoint used by the code exchange and by refresh. */
      "token_url"?: string
      /** Static headers added to every backend request. */
      "headers"?: Record<string, string>
      /** Server-side fallback for Messages requests that name none: off (default), default, or models. */
      "fallback_mode"?: "off" | "default" | "models"
      /** The ordered chain fallback_mode models installs; at most three are sent. */
      "fallback_models"?: string[]
      /** Turn a client's magic cache string in a Messages or count_tokens body into cache_control. */
      "enable_claude_magic_cache"?: boolean
      /** Client to present as: cli (default, interactive Claude Code) or agent_sdk (Claude Agent SDK: an sdk-* user agent and SDK billing turn fields). */
      "client_identity"?: "cli" | "agent_sdk"
      /** Place the client's identity system block after the billing block: Claude Code's for cli, the Agent SDK's for sdk-* entrypoints. Off by default. */
      "identity_system_block"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code"
    login_variant: "claude_ai" | "setup_token"
    credential_kind: "oauth" | "api_key"
    credentials: {
      "oauth": {
        "refresh_token": string
        "access_token"?: string
      }
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Claude Web (claude.ai session) */
  "claudeweb": {
    base_url: string | undefined
    config: {
      /** Text placed before the flattened conversation in every prompt. */
      "prompt"?: string
      /** The timezone the web request declares; defaults to UTC. */
      "timezone"?: string
      /** Per-step URL overrides keyed claudeweb_upload, claudeweb_completion, claudeweb_bootstrap and friends; the organization and conversation placeholders are substituted. */
      "endpoints"?: Record<string, string>
      /** Static headers added to every claude.ai request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: never
    login_variant: never
    credential_kind: "cookie"
    credentials: {
      "cookie": {
        "session_key"?: string
        "cookie"?: string
        "device_id"?: string
      }
    }
  }
  /** Cline */
  "cline": {
    base_url: string | undefined
    config: {
      /** Where the device login starts; defaults to WorkOS's device authorization endpoint. */
      "device_authorization_url"?: string
      /** Where the device login polls for the WorkOS token pair. */
      "token_url"?: string
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key" | "device_code"
    login_variant: never
    credential_kind: "api_key" | "oauth"
    credentials: {
      "api_key": {
        "api_key": string
      }
      "oauth": {
        "access_token": string
        "refresh_token"?: string
        "user_id"?: string
      }
    }
  }
  /** Cloudflare AI Gateway */
  "cloudflare_ai_gateway": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request, such as cf-aig-* switches. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
        "account_id"?: string
        "gateway_id"?: string
        "quota_api_key"?: string
        "quota_account_id"?: string
      }
    }
  }
  /** OpenAI Codex (ChatGPT) */
  "codex": {
    base_url: string | undefined
    config: {
      /** OAuth issuer used for login and refresh; defaults to https://auth.openai.com. */
      "issuer"?: string
      /** The `originator` the backend sees; defaults to codex_cli_rs. */
      "originator"?: string
      /** Static headers added to every backend request. */
      "headers"?: Record<string, string>
      /** Give non-CLI clients the CLI's session, thread, window and turn identity headers. On by default. */
      "synthesize_cli_identity"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code" | "device_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "access_token": string
        "refresh_token"?: string
        "chatgpt_account_id"?: string
      }
    }
  }
  /** Command Code */
  "commandcode": {
    base_url: string | undefined
    config: {
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Project identity sent to the CLI API; defaults to gproxy. */
      "project_slug"?: string
      /** Send x-cmd-zdr: 1, matching CMD_ZDR=1 in the CLI. */
      "zero_data_retention"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key" | "authorization_code"
    login_variant: never
    credential_kind: "api_key" | "oauth"
    credentials: {
      "api_key": {
        "api_key": string
      }
      "oauth": {
        "access_token": string
      }
    }
  }
  /** GitHub Copilot CLI */
  "copilotcli": {
    base_url: string | undefined
    config: {
      /** `individual`, `business` or `enterprise`. Overrides the inference origin GitHub reports when base_url names none. */
      "account_type"?: "individual" | "business" | "enterprise"
      /** Where the account is probed (copilot_internal/user); defaults to https://api.github.com. */
      "github_api_url"?: string
      /** Where the device login starts; defaults to GitHub's device code endpoint. */
      "device_authorization_url"?: string
      /** Where the device login polls for the GitHub token. */
      "token_url"?: string
      /** Scope the device login asks for; defaults to the CLI's read:user,read:org,repo,gist,codespace. */
      "scope"?: string
      /** Static headers added to every inference request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "device_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "access_token": string
      }
    }
  }
  /** Custom (API key) */
  "custom": {
    base_url: string
    config: {
      /** Wire dialects the upstream accepts natively. Empty accepts openai, openai_chat, claude, gemini and gemini_interactions. */
      "dialects"?: Array<"openai" | "openai_chat" | "claude" | "gemini" | "gemini_interactions" | "openai_responses_websocket">
      /** Header carrying the API key instead of each family's own, e.g. `api-key`. */
      "auth_header"?: string
      /** Prefix written before the key when auth_header is set. */
      "auth_prefix"?: string
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Turn a client's magic cache string in a Claude-dialect body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Turn a client's magic cache string in an OpenAI Chat or Responses body into prompt_cache_breakpoint. */
      "enable_openai_magic_cache"?: boolean
      /** Claude refusal fallback: off (default), default (recommended model), or models. */
      "fallback_mode"?: "off" | "default" | "models"
      /** Ordered fallback model IDs; duplicates and the primary model are skipped, at most three. */
      "fallback_models"?: string[]
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
      /** Wrap custom text tools for Chat endpoints that only accept functions. */
      "function_tools_only"?: boolean
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Alibaba DashScope */
  "dashscope": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** DeepSeek */
  "deepseek": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Devin (Windsurf, server.codeium.com) */
  "devin": {
    base_url: string | undefined
    config: {
      /** Devin browser PKCE authorization endpoint. */
      "authorize_url"?: string
      /** Devin authorization-code exchange endpoint. */
      "token_url"?: string
      /** ClientMetadata #12 and #28, and the quota call's ideName and clientName; defaults to the CLI's internal name, chisel. #1 on the chat and model list calls is always devin-cli. */
      "client_name"?: string
      /** ClientMetadata #2 and #7; defaults to the captured CLI build (3000.17.20). */
      "client_version"?: string
      /** ClientMetadata #4; defaults to en. */
      "locale"?: string
      /** ClientMetadata #5; defaults to windows, as the capture carried. */
      "os"?: string
      /** Operator-defined model aliases and additional selectors. Discovery uses the live upstream catalogue; unmapped selectors pass through unchanged and are never downgraded to another model. */
      "models"?: Record<string, string>
      /** CompletionConfig #2 when the request names no cap; defaults to 128000, as the CLI sends. */
      "max_tokens"?: number
      /** CompletionConfig #3; defaults to 400, as Devin CLI 3000.15.14 sends. Also accepted as context_window. */
      "max_newlines"?: number
      /** Static headers added to every call. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "session_token": string
        "device_seed"?: string
        "fingerprint"?: string
      }
    }
  }
  /** Factory Droid */
  "factory": {
    base_url: string | undefined
    config: {
      /** Where the device login and the refresh talk. */
      "workos_base_url"?: string
      /** WorkOS client id of the device login. */
      "client_id"?: string
      /** Droid CLI version reported in User-Agent and x-client-version. */
      "client_version"?: string
      /** Model id to x-api-provider value (anthropic, openai, google, xai, fireworks, baseten, mistral, ...), over the built-in table. */
      "api_providers"?: Record<string, string>
      /** Static headers added to every inference request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key" | "device_code"
    login_variant: never
    credential_kind: "api_key" | "oauth"
    credentials: {
      "api_key": {
        "api_key": string
      }
      "oauth": {
        "access_token": string
        "refresh_token"?: string
        "organization_id"?: string
      }
    }
  }
  /** Gemini CLI (Code Assist) */
  "geminicli": {
    base_url: string | undefined
    config: {
      /** Google OAuth authorization endpoint for the browser step. */
      "authorize_url"?: string
      /** Google OAuth token endpoint used by the code exchange and by refresh. */
      "token_url"?: string
      /** Static headers added to every Code Assist request. */
      "headers"?: Record<string, string>
      /** Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way. */
      "enable_gemini_magic_tool_delivery"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "refresh_token": string
        "access_token"?: string
        "project_id"?: string
      }
    }
  }
  /** GLM API / Z.ai */
  "glm": {
    base_url: string | undefined
    config: {
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** GLM Coding Plan / Z.ai */
  "glmcode": {
    base_url: string | undefined
    config: {
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Google AI plan (AI Ultra) */
  "google_ai_plan": {
    base_url: string | undefined
    config: {
      /** Your own OAuth client, if Google approved one for you; overrides the preset chosen at sign-in. */
      "client_id"?: string
      /** Secret of the configured client_id. */
      "client_secret"?: string
      /** `<harness>/<semver>` user agent Google attributes plan traffic by; overrides the preset's, else gproxy's with your own client. */
      "user_agent"?: string
      /** Google OAuth authorization endpoint for the browser step. */
      "authorize_url"?: string
      /** Google OAuth token endpoint used by the code exchange and by refresh. */
      "token_url"?: string
      /** Static headers added to every generation request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code"
    login_variant: "opencode" | "openclaw"
    credential_kind: "oauth"
    credentials: never
  }
  /** Grok Build (xAI account) */
  "grokbuild": {
    base_url: string | undefined
    config: {
      /** Origin for xAI's own image, speech, transcription and video paths; defaults to https://api.x.ai/v1. */
      "media_base_url"?: string
      /** Origin the billing probe reads; defaults to the chat proxy, which is the only surface that answers it. */
      "usage_base_url"?: string
      /** Device authorization endpoint; defaults to https://auth.x.ai/oauth2/device/code. */
      "oauth_device_code_url"?: string
      /** Token endpoint used by the device poll and by refresh; defaults to https://auth.x.ai/oauth2/token. */
      "oauth_token_url"?: string
      /** Static headers added to every request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "device_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "access_token": string
        "refresh_token"?: string
      }
    }
  }
  /** Moonshot (Kimi) */
  "kimi": {
    base_url: string | undefined
    config: {
      /** `platform` or `code`. Says whether this provider's upstream answers Claude Messages natively; read off base_url when unstated. */
      "product"?: "platform" | "code"
      /** Where the device login and refresh talk; defaults to https://auth.kimi.com. */
      "oauth_host"?: string
      /** Version announced in user-agent and x-msh-version. */
      "cli_version"?: string
      /** Machine name announced in x-msh-device-name; a hostname-like name derived from the device id when unset. */
      "device_name"?: string
      /** Hardware announced in x-msh-device-model; `Linux <os_version> <arch>` when unset. */
      "device_model"?: string
      /** Release announced in x-msh-os-version; a Linux kernel release derived from the device id when unset. */
      "os_version"?: string
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key" | "device_code"
    login_variant: never
    credential_kind: "api_key" | "oauth"
    credentials: {
      "api_key": {
        "api_key": string
      }
      "oauth": {
        "access_token": string
        "refresh_token"?: string
        "device_id"?: string
      }
    }
  }
  /** Kiro (AWS CodeWhisperer) */
  "kiro": {
    base_url: string | undefined
    config: {
      /** Region for both Kiro planes and for the AWS OIDC host an Identity Center credential refreshes against; defaults to us-east-1. */
      "region"?: string
      /** Origin replacing https://management.{region}.kiro.dev, which serves the model catalogue and the usage limits. */
      "management_base_url"?: string
      /** The Kiro desktop auth host the device login and its refresh talk to. */
      "auth_base_url"?: string
      /** CodeWhisperer profile ARN for credentials whose login did not report one; a credential's own wins. */
      "profile_arn"?: string
      /** Identity provider the device login opens when the login names none: github or google. */
      "login_provider"?: "github" | "google"
      /** The Identity Center portal the authorization code is issued by; defaults to the Builder ID portal. */
      "sso_start_url"?: string
      /** Static headers added to every request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "device_code" | "authorization_code"
    login_variant: "github" | "google" | "aws"
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "access_token": string
        "refresh_token"?: string
        "profile_arn"?: string
        "region"?: string
        "client_id"?: string
        "client_secret"?: string
      }
    }
  }
  /** MiniMax */
  "minimax": {
    base_url: string | undefined
    config: {
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** NVIDIA NIM */
  "nvidia": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** OpenAI */
  "openai": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Turn a client's magic cache string in a Chat Completions or Responses body into prompt_cache_breakpoint. The strings are stripped either way. */
      "enable_openai_magic_cache"?: boolean
      /** Origin of the organization cost report when it differs from base_url. */
      "quota_base_url"?: string
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
        "quota_api_key"?: string
      }
    }
  }
  /** OpenCode Go */
  "opencodego": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Turn a client's magic cache string in a Claude-dialect body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Turn a client's magic cache string in an OpenAI Chat or Responses body into prompt_cache_breakpoint. */
      "enable_openai_magic_cache"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
      /** Wrap custom text tools for Chat endpoints that only accept functions. */
      "function_tools_only"?: boolean
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** OpenCode Zen */
  "opencodezen": {
    base_url: string | undefined
    config: {
      /** Where the device login and the refresh talk. */
      "console_base_url"?: string
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Turn a client's magic cache string in a Claude-dialect body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Turn a client's magic cache string in an OpenAI Chat or Responses body into prompt_cache_breakpoint. */
      "enable_openai_magic_cache"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
      /** Wrap custom text tools for Chat endpoints that only accept functions. */
      "function_tools_only"?: boolean
    }
    login_mode: "api_key" | "device_code"
    login_variant: never
    credential_kind: "api_key" | "oauth"
    credentials: {
      "api_key": {
        "api_key": string
      }
      "oauth": {
        "access_token": string
        "refresh_token"?: string
      }
    }
  }
  /** OpenDesign */
  "opendesign": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
      /** Wrap custom text tools for Chat endpoints that only accept functions. */
      "function_tools_only"?: boolean
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** OpenRouter */
  "openrouter": {
    base_url: string | undefined
    config: {
      /** HTTP-Referer sent when the client sends none; OpenRouter attributes traffic to it. */
      "referer"?: string
      /** X-Title sent when the client sends none. */
      "title"?: string
      /** Default provider routing preferences (order, only, ignore, allow_fallbacks, sort, require_parameters, data_collection, quantizations, max_price), forwarded as the body's `provider`. */
      "provider"?: Record<string, JsonValue>
      /** Routing preferences per upstream model name, each replacing `provider` whole for that model. */
      "model_providers"?: Record<string, Record<string, JsonValue>>
      /** Ask for usage.include so the reply reports the price charged; on by default. */
      "usage_accounting"?: boolean
      /** Rewrite OpenAI's service_tier `fast` into OpenRouter's `priority`; on by default. */
      "normalize_service_tier"?: boolean
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** Turn a client's magic cache string in a Claude-dialect body into cache_control. The strings are stripped either way. */
      "enable_claude_magic_cache"?: boolean
      /** Turn a client's magic cache string in an OpenAI Chat or Responses body into prompt_cache_breakpoint. */
      "enable_openai_magic_cache"?: boolean
      /** Claude refusal fallback: off (default), default (recommended model), or models. */
      "fallback_mode"?: "off" | "default" | "models"
      /** Ordered fallback model IDs; duplicates and the primary model are skipped, at most three. */
      "fallback_models"?: string[]
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** OrcaTerm */
  "orcaterm": {
    base_url: string | undefined
    config: {
      /** Use OrcaTerm's international account and LightAI endpoints. Defaults to false. */
      "international"?: boolean
      /** Override the OrcaTerm account origin used for OAuth, cookie initialization and token refresh. */
      "site_url"?: string
      /** OAuth login provider: wechat, txcloud, google or github. Defaults to wechat in China and google internationally. */
      "oauth_provider"?: "wechat" | "txcloud" | "google" | "github"
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "device_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "cookie": string
        "uin"?: string
        "owner_uin"?: string
      }
    }
  }
  /** Google AI Studio Playground */
  "playground": {
    base_url: string | undefined
    config: {
      /** IANA timezone sent with the Playground request. */
      "timezone"?: string
      /** Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way. */
      "enable_gemini_magic_tool_delivery"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: never
    login_variant: never
    credential_kind: "cookie"
    credentials: {
      "cookie": {
        "cookie": string
        "auth_user"?: string
      }
    }
  }
  /** Trae */
  "trae": {
    base_url: string | undefined
    config: {
      /** Use international Trae; defaults to mainland China. Account region selects the international service origin. */
      "international"?: boolean
      /** Authentication and account API origin override. Normally selected from the edition and account region. */
      "auth_base_url"?: string
      /** Desktop version override. Defaults to the audited edition's version. */
      "ide_version"?: string
      /** Static upstream headers; account authentication and device identity remain credential-owned. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "authorization_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: never
  }
  /** Vercel AI Gateway */
  "vercel": {
    base_url: string | undefined
    config: {
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Place Claude cache breakpoints at magic cache strings. */
      "enable_claude_magic_cache"?: boolean
      /** Place OpenAI cache breakpoints at magic cache strings. */
      "enable_openai_magic_cache"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
  /** Google Vertex AI */
  "vertex": {
    base_url: string | undefined
    config: {
      /** Google Cloud project id. Required unless the service-account key carries its own project_id. */
      "project"?: string
      /** Vertex region, for example us-central1, europe-west4 or global. Decides both the origin host and the method path; credential location overrides this default; defaults to us-central1. */
      "location"?: string
      /** Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way. */
      "enable_gemini_magic_tool_delivery"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: never
    login_variant: never
    credential_kind: "service_account"
    credentials: {
      "service_account": {
        "client_email": string
        "private_key": string
        "project_id"?: string
        "location"?: string
        "token_uri"?: string
      }
    }
  }
  /** Google Vertex AI Express */
  "vertexexpress": {
    base_url: string | undefined
    config: {
      /** Vertex region, for example us-central1 or global. Credential location overrides this default; defaults to global. Only the origin changes, not the publisher-scoped path. */
      "location"?: string
      /** Deliver the reply through a function call when a client embeds a magic tool delivery string in a Gemini generateContent body, and wrap the text between the wrap strings into the function's description. The strings are stripped either way. */
      "enable_gemini_magic_tool_delivery"?: boolean
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
        "location"?: string
      }
    }
  }
  /** Volcengine Agent Plan */
  "volcengine_agent": {
    base_url: string | undefined
    config: {
      /** Plan edition: personal (default) or enterprise. Enterprise quota requires credential metadata.seat_id. */
      "edition"?: "personal" | "enterprise"
      /** Ark control-plane origin. Model discovery, plan information and quota require access_key_id and secret_access_key in the credential secret. */
      "control_base_url"?: string
      /** Agent Plan speech origin for HTTP TTS. */
      "speech_base_url"?: string
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
        "access_key_id"?: string
        "secret_access_key"?: string
        "session_token"?: string
        "seat_id"?: string
        "project_name"?: string
      }
    }
  }
  /** Volcengine Coding Plan */
  "volcengine_coding": {
    base_url: string | undefined
    config: {
      /** Plan edition: personal (default) or enterprise. Enterprise quota requires credential metadata.seat_id. */
      "edition"?: "personal" | "enterprise"
      /** Ark control-plane origin. Model discovery, plan information and quota require access_key_id and secret_access_key in the credential secret. */
      "control_base_url"?: string
      /** Agent Plan speech origin for HTTP TTS. */
      "speech_base_url"?: string
      /** Static upstream headers. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
        "access_key_id"?: string
        "secret_access_key"?: string
        "session_token"?: string
        "seat_id"?: string
        "project_name"?: string
      }
    }
  }
  /** WorkBuddy (Tencent Copilot) */
  "workbuddy": {
    base_url: string | undefined
    config: {
      /** Use WorkBuddy AI's international service and login platform. Defaults to false (mainland). */
      "international"?: boolean
      /** Plugin version reported in x-ide-version and in the user agent. */
      "ide_version"?: string
      /** What x-ide-name claims the plugin runs inside; the CLI says CLI. */
      "ide_name"?: string
      /** What x-ide-type claims the plugin runs inside; the CLI says CLI. */
      "ide_type"?: string
      /** The intent x-agent-intent asks the agent surface for; the CLI says craft. */
      "agent_intent"?: string
      /** Static headers added to every request. */
      "headers"?: Record<string, string>
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "device_code"
    login_variant: never
    credential_kind: "oauth"
    credentials: {
      "oauth": {
        "access_token": string
        "refresh_token"?: string
        "user_id": string
        "domain"?: string
        "enterprise_id"?: string
        "department_full_name"?: string
      }
    }
  }
  /** xAI (Grok) */
  "xai": {
    base_url: string | undefined
    config: {
      /** Static headers added to every upstream request. */
      "headers"?: Record<string, string>
      /** An xAI management key, which is not the inference key. Without it there is no billing surface to read. */
      "quota_api_key"?: string
      /** The team whose prepaid balance and postpaid limit the probe reads. */
      "quota_team_id"?: string
      /** Management origin; defaults to https://management-api.x.ai. */
      "quota_base_url"?: string
      /** Additional client headers to forward, unioned with the global allow-list and channel defaults. */
      "allowed_headers"?: string[]
    }
    login_mode: "api_key"
    login_variant: never
    credential_kind: "api_key"
    credentials: {
      "api_key": {
        "api_key": string
      }
    }
  }
}

export type Access = "session" | { "key": string } | { "grant": { id: string, client_id: string, key_id: string | null, } };

/**
 * Who a call belongs to and is charged to.
 */
export type Account = { user_id: string,
/**
 * None for the personal account.
 */
organization_id: string | null, };

/**
 * The ownership bound to the current session, key or grant.
 */
export type AccountScope = "any" | "personal" | { "only": Array<string> } | { "except": Array<string> };

export type AccountView = { account: Account, role: Role | null,
/**
 * What the user can select besides the personal account.
 */
organizations: Array<Membership>, };

export type Accounting = { rules: PolicyRules, constraints: { [key in string]: Constraint }, credentials: { [key in string]: CredentialPolicy }, books: Array<Edition<PriceBook>>, plans: Array<Edition<PricePlan>>, };

/**
 * How work shared by several requests is resold.
 */
export type Allocation = "full" | "shared";
export const AllocationValues = ["full", "shared"] as const

export type AllowanceCycle = { id: string,
/**
 * The credential may have been deleted since.
 */
credential_id: string, dimension: string, models: ModelScope, starts_at_ms: number,
/**
 * When the vendor announced the reset.
 */
ends_at_ms: number | null,
/**
 * None for the present cycle.
 */
closed_at_ms: number | null,
/**
 * `first_use`, `rollover`, `server_reset` or `manual_reset`.
 */
opened_by: string,
/**
 * The start was worked out by the gateway instead of reported.
 */
estimated: boolean,
/**
 * The last reported share, in millionths.
 */
used: number | null, used_at_ms: number | null,
/**
 * In billionths, by currency.
 */
cost: { [key in string]: number }, };

/**
 * Where an amount comes from.
 */
export type AmountBasis = "confirmed" | "contract" | "estimated" | "free";
export const AmountBasisValues = ["confirmed", "contract", "estimated", "free"] as const

/**
 * In billionths of the currency unit.
 */
export type Amounts = { confirmed: number, contract: number, estimated: number, adjusted: number, };

/**
 * Which try of a request an upstream exchange belongs to. One attempt may
 * perform several exchanges, for example a credential refresh and a retry.
 */
export type Attempt = { id: string, ordinal: number, };

export type Audience = { scope: AccountScope, users: Selector<string>, };

export type Backend = "reqwest" | "wreq" | "reqwest_native";
export const BackendValues = ["reqwest", "wreq", "reqwest_native"] as const

export type BillingIdentity = { user_id: string, organization_id: string | null, access: Access, };

export type BillingReport = { from_ms: number, until_ms: number, by?: Dimension | null, all_members?: boolean, };

/**
 * Counts of units, and their totals. The time of a unit is when it was opened.
 */
export type BillingStats = { key: string | null,
/**
 * Without those rejected or released.
 */
units: number,
/**
 * Neither settled nor unknown yet.
 */
pending: number, succeeded: number, partial: number, failed: number, cancelled: number, rejected: number, unknown: number,
/**
 * Settled without an amount.
 */
unpriced: number,
/**
 * Settled without any quantity.
 */
unmeasured: number, amounts: { [key in string]: Amounts },
/**
 * Details overlap their parent, see [`Metric`].
 */
quantities: { [key in Metric]?: number }, };

/**
 * A keyed BLAKE3 digest. The key is derived from the [`Scope`](crate::Scope).
 */
export type BlobId = string;

export type BodyContent = { "single": Decoded } | { "events": Array<DecodedEvent> } | { "multipart": Array<DecodedPart> };

/**
 * A body as known without loading it.
 */
export type BodyInfo = { direction: Direction,
/**
 * Zero unless one record holds several turns.
 */
turn: number, state: BodyState,
/**
 * Bytes observed on the wire, including any that were not kept.
 */
size: number, };

export type BodyState = "complete" | "partial" | "withheld" | "pruned";
export const BodyStateValues = ["complete", "partial", "withheld", "pruned"] as const

export type BodyTurn = { turn?: number, };

export type BudgetWindow = { "calendar": CalendarPeriod } | { "first_use": { seconds: number, } } | { "rolling": { seconds: number, } };

export type CalendarPeriod = "total" | { "fixed": { anchor_ms: number, duration_ms: number, } } | { "day": string } | { "week": string } | { "month": string };

export type Capacity = "Stop" | { "WaitMillis": number };

/**
 * What to record on each side. The four switches are independent.
 */
export type CaptureConfig = { downstream: SideCapture, upstream: SideCapture, };

/**
 * Limits carried by a key or grant. It only narrows what the user may do.
 */
export type Ceiling = { when: Condition, management: Array<ManagementAction>, };

export type Challenge = { "mode": "authorization_code", authorize_url: string, manual: boolean, redirect_uri: string, } | { "mode": "device_code", user_code: string, verification_uri: string, verification_uri_complete: string | null, interval_secs: number, expires_at_ms: number | null, };

/**
 * Optional abilities beyond protocol operations. All false is a legitimate
 * channel: an API-key upstream needs none of them.
 */
export type ChannelCapabilities = {
/**
 * `CredentialRefresh`: the credential can be renewed without a person.
 */
refresh: boolean,
/**
 * `QuotaQuery`: the upstream can be asked about the account's balance.
 */
quotaQuery: boolean,
/**
 * `QuotaReset`: a spent window can be reopened against the upstream.
 */
quotaReset: boolean,
/**
 * `ChannelServices`: non-protocol endpoints of the upstream's own client.
 */
services: boolean,
/**
 * The channel serves at least one operation over a WebSocket. Not
 * derivable from an accessor; a channel that overrides a socket operation
 * declares it.
 */
websocket: boolean,
/**
 * `QuotaModel::allows_paid_usage` reads the credential metadata flag
 * `allow_paid_usage`, so the console offers the switch. Not derivable
 * either: the method has a default, and overriding it is invisible here.
 */
paidUsage: boolean, };

export type ChannelInfo = { credentialForms: Array<CredentialForm>, choices: { [key in string]: Array<string> },
/**
 * Matches `BaseChannel::id` and the provider's `channel` column.
 */
id: string, displayName: string,
/**
 * Empty means no login flow is offered for this channel.
 */
loginModes: Array<LoginMode>,
/**
 * Named choices inside those flows; empty means each mode is one choice
 * (`UpstreamKind::login_variants`).
 */
loginVariants: Array<LoginVariant>,
/**
 * Stored credential types accepted on manual creation, distinct from login flows.
 */
credentialKinds: Array<string>, capabilities: ChannelCapabilities, configKeys: Array<ConfigKey>, };

/**
 * A priced unit with all that is needed to compute it again: the exact line
 * amounts are summed, rounded by `settlement` and raised to the minimum.
 */
export type Charge = { quote: PriceQuote | null, status: ChargeStatus, source: ChargeSource,
/**
 * How the amount, or a cost it resells, was estimated.
 */
estimate: ChargeEstimate | null,
/**
 * The sum of the lines, `rounding` and `minimum_top_up`. Absent, never
 * zero, when nothing is known or nothing is to be billed.
 */
amount: Money | null, lines: Array<ChargeLine>, settlement: PriceSettlement | null, rounding: number, minimum_top_up: number, specs: PriceSpecs, issues: Array<ChargeIssue>,
/**
 * The computed amount that a provider's figure replaced. The lines and
 * issues explain this one.
 */
calculated: Money | null, };

export type ChargeEstimate = { method: string, version: number, };

export type ChargeIssue = { "unpriced": Metric } | { "unmeasured": Metric } | { "conflict": Metric } | { "mixed_cache": Metric } | { "cost_pending": string } | { "cost_currency": string } | "cost_missing";

export type ChargeItem = { "metric": { metric: Metric, origin: PriceOrigin, } } | { "cost": { unit: string, kind: string, } };

export type ChargeLine = { item: ChargeItem,
/**
 * After rounding up to the price's increment.
 */
quantity: number, unit_nanos: number, per: number, multipliers: Array<Factor>,
/**
 * `quantity * unit_nanos / per * multipliers`. Fractions of a nano carry
 * over to the next line.
 */
nanos: number, };

export type ChargeSource = "contract" | "subscription" | "resale" | "provider";
export const ChargeSourceValues = ["contract", "subscription", "resale", "provider"] as const

export type ChargeStatus = "free" | "statistics_only" | "final" | "partial" | "unknown";
export const ChargeStatusValues = ["free", "statistics_only", "final", "partial", "unknown"] as const

export type ClientProfile = { proxy?: ClientProxy, backend?: Backend, retry?: RetryPolicy, connect_timeout_ms?: number, pool_idle_timeout_ms?: number, pool_max_idle_per_host?: number, gzip?: boolean, brotli?: boolean, deflate?: boolean, zstd?: boolean,
/**
 * JSON null disables the channel identity. An absent field inherits it.
 */
emulation?: string, };

export type ClientProxy = "direct" | "system" | { "explicit": ProxyRef };

export type Completeness = "missing" | "partial" | "complete";
export const CompletenessValues = ["missing", "partial", "complete"] as const

/**
 * All fields must match. An operation without a model never belongs to a model group.
 */
export type Condition = { scope: AccountScope, users: Selector<string>, keys?: Array<string>, operations?: Array<string>, public_models: Selector<string>, providers: Selector<string>, upstream_models: Selector<UpstreamModel>, credentials?: Array<string>, };

export type ConfigDocument = { network: NetworkSettings, providers: Array<Provider>, offers: { [key in string]: Offers },
/**
 * How long an idle session keeps preferring its last credential.
 */
session_ttl_secs: number,
/**
 * The revision in its rules is replaced by the published one.
 */
accounting: Accounting, default_strategy: SchedulingPolicy, strategies: { [key in string]: SchedulingPolicy }, rewrites: Array<RewriteRule>, rule_sets: Array<RuleSet>,
/**
 * Rule sets by provider ID, in execution order.
 */
provider_rule_sets: { [key in string]: Array<RuleSetBinding> }, execution: Execution, capture: CaptureConfig, trace: boolean, retention: Retention, tokenizers: TokenizerConfig, };

/**
 * One entry of a provider's configuration. Unless noted, the name is a key of
 * the provider's `config` JSON; `base_url` is the provider's own column.
 */
export type ConfigKey = { name: string, kind: ConfigKeyKind,
/**
 * The provider cannot serve a request without it. Everything else has a
 * default.
 */
required: boolean, description: string,
/**
 * Display-only default or URL template; never written into config by the UI.
 */
placeholder: string | null, };

/**
 * How a configuration value is written, for form rendering and validation.
 */
export type ConfigKeyKind = "string" | "bool" | "integer" | "json" | "header_list";
export const ConfigKeyKindValues = ["string", "bool", "integer", "json", "header_list"] as const

export type ConfigPreview = { base_revision: number, changed_sections: Array<string>, affected_organizations: Array<string>, global: boolean, added: Array<string>, changed: Array<string>, removed: Array<string>, enabled_providers: number, credentials: number, };

/**
 * Who published a revision, when and why. Author and reason are empty if the
 * publisher gave none.
 */
export type ConfigRevision = { revision: number, author: string, reason: string, created_at_ms: number, };

export type ConfigStatus = { active_revision: number, stored_revision: number, rejected_revision: number | null, };

/**
 * Desktop IPC uses the same path, JSON and authorization as HTTP.
 */
export type ConsoleRequest = { method: string, path: string, headers: Array<[string, string]>, body?: string | null, };

export type ConsoleResponse = { status: number, body: string, };

export type ConsoleUser = { id: string, username: string, enabled: boolean, has_password: boolean, administrator: boolean, };

export type Constraint = { scope: QuotaScope, kind: ConstraintKind, };

export type ConstraintKind = { "budget": { measure: Measure, maximum: number, enforcement: Enforcement, window: BudgetWindow, } } | { "rate": { maximum: number, seconds: number, } } | { "concurrent": { maximum: number, ttl_secs: number, } };

export type CreateCredential = { channel?: string | null, id: string, secret?: string | null, auth_kind?: string | null, fields?: { [key in string]: string } | null, };

export type CreateOAuthClient = {
/**
 * Generated if omitted.
 */
id?: string | null, auth: OAuthClientAuth, settings: OAuthClientSettings, };

export type CreateOrganization = { id: string, name: string, owner_id: string, };

export type CredentialField = { name: string, required: boolean, secret: boolean, long: boolean, extra: boolean, prefix?: string, placeholder?: string, };

export type CredentialFile = "service_account" | "tokens" | "cookies";
export const CredentialFileValues = ["service_account", "tokens", "cookies"] as const

export type CredentialForm = { id: string, parts: Array<CredentialField>, file?: CredentialFile, };

/**
 * What the operator decides for one credential.
 */
export type CredentialPolicy = { cooldown?: FailureCooldown,
/**
 * The upstream account behind this credential. Credentials of the same
 * channel with the same ID share the limits counted per account. None
 * falls back to the account that the channel reported, if any.
 */
account?: string, disabled: boolean,
/**
 * Continue past exhausted limits that the channel reports as extendable.
 * Ceilings, other limits and refusals still apply.
 */
allow_paid_usage: boolean,
/**
 * Stop at this used share of a dimension, in millionths.
 */
max_used: { [key in string]: number }, };

export type CredentialRef = { id: string,
/**
 * What people call it. Requests and records use the ID.
 */
label?: string, weight: number | null,
/**
 * Requests this instance runs in parallel before the scheduler sees the
 * credential as full. Use a concurrent constraint for a shared hard limit.
 */
slots: number | null, network?: NetworkBinding, };

/**
 * How one provider picks among its credentials that are tied after the filter
 * and order of the policy. It takes the place of the policy's `select`.
 */
export type CredentialStrategy = "round_robin" | "earliest_reset" | "sticky" | "round_robin_affinity";
export const CredentialStrategyValues = ["round_robin", "earliest_reset", "sticky", "round_robin_affinity"] as const

export type CredentialVersion = { id: string, version: number, };

/**
 * Metadata only. No response carries a secret or its ciphertext.
 */
export type CredentialView = { id: string,
/**
 * None if the configuration names a credential that is not stored.
 */
version: number | null, enabled: boolean, providers: Array<string>, };

export type CyclesPage = { credential_id?: string | null,
/**
 * Start of the last cycle of the previous page.
 */
before_ms?: number | null, before_id?: string | null, limit?: number | null, };

export type Decoded = { "json": JsonValue } | { "text": string } | "media" | { "close": { code: number, reason: string, } } | { "withheld": { size: number, } };

export type DecodedEvent = { turn?: number | null, sequence: number, at_ms: number, name: string | null, data: Decoded, };

export type DecodedPart = { name: string, file_name: string | null, data: Decoded, };

/**
 * What an organization may configure for itself.
 */
export type Delegation = { id: string, organization: string, rules: Array<RuleKind>, when: Condition, management: Array<ManagementAction>, };

/**
 * How to split a report. With groups, a unit appears once in each of its
 * groups, so those rows must not be added up.
 */
export type Dimension = "user" | "organization" | "key" | "grant" | "client" | "provider" | "credential" | "account" | "model" | "operation" | "purpose" | "price_rule" | "outcome" | "user_group" | "provider_group" | "model_group" | { "time": { width_ms: number, offset_ms: number, } };

export type Direction = "request" | "response";
export const DirectionValues = ["request", "response"] as const

/**
 * An immutable version, in effect from `from_ms` until the next version or
 * `until_ms`, exclusive. Later versions take effect later.
 */
export type Edition<T> = { id: string, version: number, from_ms: number, until_ms: number | null, terms: T, };

export type Effect = "allow" | "deny";
export const EffectValues = ["allow", "deny"] as const

export type Enforcement = "notify" | "soft" | "strict";
export const EnforcementValues = ["notify", "soft", "strict"] as const

export type ErrorInfo = { kind: ErrorKind, stage: Stage | null, message: Redacted, };

export type ErrorKind = "authentication" | "forbidden" | "rate_limited" | "capacity" | "timeout" | "transport" | "client" | "upstream" | "protocol" | "conversion" | "cancelled" | "abnormal_close" | "internal";
export const ErrorKindValues = ["authentication", "forbidden", "rate_limited", "capacity", "timeout", "transport", "client", "upstream", "protocol", "conversion", "cancelled", "abnormal_close", "internal"] as const

export type Exchange = { "type": "http" } & HttpExchange | { "type": "web_socket", handshake: HttpExchange, close_code: number | null, } | { "type": "turn",
/**
 * Record ID of the connection.
 */
connection_id: string, ordinal: number, };

export type Exclude<T = string> = { ids: Array<T>, groups: Array<string>, };

export type Execution = { deadline_secs: number, resource_ttl_secs: number,
/**
 * Public gateway URL including the mount prefix. Omit for relative upload URLs.
 */
upload_base_url?: string, stream_idle_secs: number, attempts: number, max_exchanges: number,
/**
 * Maximum bytes per framed record.
 */
event_limit: number,
/**
 * Maximum bytes of a JSON body that has to be buffered.
 */
document_limit: number, };

export type Expression = string;

/**
 * A multiplier with up to six decimals, serialized as a string such as "0.8".
 */
export type Factor = string;

/**
 * Failures count per credential, operation and upstream model.
 */
export type FailureCooldown = { threshold: number, step_secs: number, maximum_secs: number, };

/**
 * Applies only to upstream failures already cleared for replay by the engine.
 */
export type Fallback = "Stop" | "SameCredential" | "NextCredential" | "NextProvider" | "NextCandidate";
export const FallbackValues = ["Stop", "SameCredential", "NextCredential", "NextProvider", "NextCandidate"] as const

export type FinishLogin = { session: string, callback_url?: string | null, };

export type Group<M> = {
/**
 * Letters, digits and underscores, so expressions can name it.
 */
id: string, name: string, description: string, members: Array<M>, };

export type GroupConfig = { users: Array<Group<string>>, providers: Array<Group<ProviderMember>>, public_models: Array<Group<ModelMember>>, upstream_models: Array<Group<UpstreamMember>>, };

export type HttpExchange = { method: string, url: Redacted, request_headers: Array<[string, Redacted]>, status: number | null, response_headers: Array<[string, Redacted]>, };

/**
 * The authenticated caller. Upstream records carry the caller they serve.
 */
export type Identity = { user_id: string | null,
/**
 * The ID of the API key, never the key itself.
 */
key_id: string | null, organization_id?: string | null, grant_id?: string | null, };

export type IssuedKey = { key: Key,
/**
 * Shown only once.
 */
secret: string, };

export type IssuedOAuthClient = { id: string,
/**
 * Only for confidential clients. It cannot be read again.
 */
secret: string | null, };

export type JsonValue = number | string | boolean | Array<JsonValue> | { [key in string]: JsonValue } | null;

/**
 * A key without its secret. Revoked keys are kept for past usage.
 */
export type Key = { id: string, user_id: string, organization_id: string | null, name: string,
/**
 * The last characters of the current secret.
 */
hint: string, policy_id: string | null, created_at_ms: number, expires_at_ms: number | null, revoked: boolean, };

export type KeyOwner = {
/**
 * Administrators name the owner of another member's key.
 */
user_id?: string | null, };

/**
 * What can be changed after a key is issued.
 */
export type KeySettings = { name: string,
/**
 * A policy that narrows what the account may do.
 */
policy_id?: string | null, expires_at_ms?: number | null, };

/**
 * The groups each participant belonged to when the unit was opened.
 */
export type LedgerGroups = { users: Array<string>, providers: Array<string>, models: Array<string>, };

/**
 * One matched rule, applied to one unit of work.
 */
export type LedgerLimit = { rule_id: string,
/**
 * Units with an equal subject share the window. Use an encoding without
 * collisions, such as the JSON of `gpmux_billing::quota::Subject`.
 */
subject: string, measure: Measure, period: LedgerPeriod, maximum: number, enforcement: Enforcement, amount: number, };

export type LedgerOutcome = "succeeded" | "partial" | "failed" | "cancelled";
export const LedgerOutcomeValues = ["succeeded", "partial", "failed", "cancelled"] as const

export type LedgerPeriod = { "cycle": { cycle: number, ends_at_ms: number | null, } } | { "first_use": { length_ms: number, } } | { "rolling": { length_ms: number, } };

/**
 * The price fixed before dispatch.
 */
export type LedgerQuote = { rule_id: string,
/**
 * The book and version, unless the rule names a price itself.
 */
book: [string, number] | null,
/**
 * Whatever else is needed to calculate the amount again.
 */
terms: JsonValue, };

/**
 * Which account a unit belongs to.
 */
export type LedgerSide = "sale" | "cost";
export const LedgerSideValues = ["sale", "cost"] as const

export type LedgerState = "open" | "sent" | "settled" | "unknown" | "released" | "rejected";
export const LedgerStateValues = ["open", "sent", "settled", "unknown", "released", "rejected"] as const

/**
 * The current state of a call or an attempt.
 */
export type LedgerUnit = { side: LedgerSide, id: string, call_id: string | null, parent_id: string | null, purpose: string | null, identity: BillingIdentity | null, provider: string | null, credential_id: string | null, account_id: string | null,
/**
 * The product of a call, the upstream model of an attempt.
 */
model: string | null, operation: string, groups: LedgerGroups, quote: LedgerQuote | null, limits: Array<LedgerLimit>, details: JsonValue, opened_at_ms: number, finished_at_ms: number | null, state: LedgerState, outcome: LedgerOutcome | null, note: string | null, currency: string | null, settled_nanos: number, adjusted_nanos: number, basis: AmountBasis | null, revision: number, };

/**
 * Quantities are in millionths of `unit`.
 */
export type Level = "unknown" | { "used": number } | { "quota": { unit: string, remaining: number, limit: number, } } | { "balance": { unit: string, remaining: number, } };

export type LimitBlock = { reason: LimitBlockReason,
/**
 * None if only a later reading or an operator can lift it.
 */
until_ms: number | null, };

export type LimitBlockReason = "exhausted" | "ceiling" | "limited";
export const LimitBlockReasonValues = ["exhausted", "ceiling", "limited"] as const

export type LimitEnd = { "resets": number } | { "expires": number };

export type LimitScope = { models: ModelScope,
/**
 * None covers every operation.
 */
operations: Array<string> | null, };

/**
 * Which usage a limit counts.
 */
export type LimitSide = "caller" | "upstream";
export const LimitSideValues = ["caller", "upstream"] as const

export type ListKeys = {
/**
 * List the keys of all members of the selected organization.
 */
all_members?: boolean, cursor?: string | null, limit: number, };

export type ListOrganizations = { cursor?: string | null, limit: number, };

export type ListProviders = { search?: string | null, cursor?: string | null, limit: number, };

export type ListRevisions = { before?: number | null, limit: number, };

/**
 * A reconstructed body. JSON is equivalent to the redacted original, but key
 * order and whitespace are not kept.
 */
export type LogBody = { content: BodyContent,
/**
 * Every media item. Its position in the JSON is null unless the bytes
 * were supplied for decoding.
 */
media: Array<MediaAt>, };

export type LogDetail = { record: LogRecord, bodies: Array<BodyInfo>, links: Array<string>, };

export type LogEntry = { record: LogRecord, bodies: Array<BodyInfo>, };

export type LogFilter = { side?: LogSide | null, user_id?: string | null, key_id?: string | null, operation?: string | null, model?: string | null, provider?: string | null, credential_id?: string | null, outcome?: Outcome | null, status?: number | null, from_ms?: number | null, until_ms?: number | null, before_ms?: number | null, before_id?: string | null, limit?: number | null, };

/**
 * One HTTP exchange, one WebSocket connection or one turn on a connection.
 */
export type LogRecord = {
/**
 * Unique across both sides, chosen by the host.
 */
id: string, side: LogSide, identity: Identity, exchange: Exchange, operation: string | null, model: string | null, provider: string | null, credential_id: string | null, attempt: Attempt | null, started_at_ms: number, first_byte_at_ms: number | null, timing: Timing, traffic: Traffic, trace?: Trace | null, ended_at_ms: number | null, outcome: Outcome, error: ErrorInfo | null, };

export type LogSide = "downstream" | "upstream";
export const LogSideValues = ["downstream", "upstream"] as const

/**
 * How a credential for an upstream comes into existence.
 */
export type LoginMode = "authorization_code" | "device_code" | "api_key";
export const LoginModeValues = ["authorization_code", "device_code", "api_key"] as const

export type LoginProgress = { "status": "pending", interval_secs: number, } | { "status": "ready", credential: CredentialVersion, };

export type LoginRequest = { "mode": "authorization_code", redirect_uri?: string, variant?: string | null, } | { "mode": "device_code", variant?: string | null, };

export type LoginStarted = {
/**
 * Names this login when it is finished.
 */
session: string, challenge: Challenge, };

/**
 * One named way into a login flow, for an upstream whose single flow fronts
 * several identity providers (Kiro's device login opens GitHub or Google; its
 * authorization code is AWS Builder ID or Identity Center). The host lists
 * variants instead of bare modes when a kind declares any, and hands the
 * chosen id to the flow as `LoginContext::variant`.
 */
export type LoginVariant = {
/**
 * Stable id the login request names; unique within the kind.
 */
id: string,
/**
 * What a UI shows. Usually a product name, so it is not translated.
 */
label: string,
/**
 * The flow this variant runs.
 */
mode: LoginMode, };

export type ManagementAction = "view_configuration" | "manage_configuration" | "manage_keys" | "manage_members" | "manage_users" | "manage_organizations" | "manage_groups" | "manage_group_members" | "manage_permissions" | "manage_prices" | "manage_limits" | "manage_strategies" | "manage_rewrites" | "manage_providers" | "manage_credentials" | "view_usage" | "view_billing" | "view_costs" | "view_logs" | "view_log_bodies";
export const ManagementActionValues = ["view_configuration", "manage_configuration", "manage_keys", "manage_members", "manage_users", "manage_organizations", "manage_groups", "manage_group_members", "manage_permissions", "manage_prices", "manage_limits", "manage_strategies", "manage_rewrites", "manage_providers", "manage_credentials", "view_usage", "view_billing", "view_costs", "view_logs", "view_log_bodies"] as const

export type ManagementCondition = { scope: AccountScope, users: Selector<string>, actions: Array<ManagementAction>, resources: Resources, ids?: Array<string>, };

export type ManagementError = "Forbidden" | "NotFound" | { "Conflict": { reason: string, } } | { "InvalidField": { field: string, reason: string, } } | "Unavailable";

/**
 * What a window counts. A settlement moves a window by the change of this
 * measure, so budgets over combined or converted amounts use a custom metric.
 */
export type Measure = { "money": string } | { "quantity": Metric };

/**
 * Decoded bytes, and how the string in the JSON was written.
 */
export type Media = { id: BlobId, size: number, mime: string | null, encoding: MediaEncoding,
/**
 * The start of a data URL, up to and including the comma.
 */
prefix?: string, };

export type MediaAt = {
/**
 * Index of the event or multipart part, otherwise zero.
 */
entry: number, path: Array<PathStep>, media: Media, };

export type MediaEncoding = "binary" | "base64" | "base64_no_pad" | "base64_url" | "base64_url_no_pad";
export const MediaEncodingValues = ["binary", "base64", "base64_no_pad", "base64_url", "base64_url_no_pad"] as const

export type Member = { organization_id: string, user_id: string, role: Role, };

export type Membership = { organization: Organization, role: Role, };

/**
 * Integer quantities. Input excludes cache reads and writes, output includes
 * reasoning. Detail counters overlap their parent and must not be added again.
 */
export type Metric = "input_tokens" | "output_tokens" | "cache_read_tokens" | "cache_write_tokens" | "cache_write5m_tokens" | "cache_write30m_tokens" | "cache_write1h_tokens" | "cache_write12h_tokens" | "reasoning_tokens" | "image_input_tokens" | "image_output_tokens" | "video_input_tokens" | "video_output_tokens" | "audio_input_tokens" | "cached_audio_input_tokens" | "audio_output_tokens" | "tool_input_tokens" | "web_searches" | "web_fetches" | "images" | "videos" | "audio_characters" | "live_milliseconds" | "audio_milliseconds" | "video_milliseconds" | "requests" | string;

/**
 * Media input counts include cached tokens without saying how many. This
 * decides how a separately priced one is billed when part of a prompt is cached.
 */
export type MixedCache = "review" | "total";
export const MixedCacheValues = ["review", "total"] as const

export type ModelAlternative = { model: string, tier?: number, weight?: number, };

export type ModelFacts = { provider: string, model: string,
/**
 * Read from the vendor's model list.
 */
vendor: Record<string, unknown>,
/**
 * Set by the operator.
 */
own: Record<string, unknown>, };

export type ModelMember = { "id": string } | { "prefix": string } | { "glob": string };

export type ModelQuery = { provider: string, model: string, };

/**
 * How a provider takes part in serving one public model.
 */
export type ModelRoute = {
/**
 * Tier of the model named in `models`. The lowest tier with an eligible
 * candidate serves, over all providers of the public model.
 */
tier?: number,
/**
 * Share within the tier. The provider's weight if omitted.
 */
weight?: number,
/**
 * More native models of this provider for the same public model.
 */
alternatives?: Array<ModelAlternative>, };

export type ModelScope = "all" | { "only": Array<string> } | { "except": Array<string> } | { "families": Array<string> };

/**
 * The facts a table can show. The rest can be long.
 */
export type ModelSummary = { provider: string, model: string, display_name: string | null, context_window: number | null, max_output_tokens: number | null,
/**
 * The operator set some of the facts.
 */
edited: boolean, };

/**
 * `nanos` are billionths of the currency's main unit.
 */
export type Money = { currency: string, nanos: number, };

export type NetworkBinding = { profile?: string, };

export type NetworkSettings = { max_clients: number, client_idle_secs: number, defaults: NetworkBinding, profiles: { [key in string]: ClientProfile }, };

export type NewPassword = { password: string, };

export type OAuthClient = { id: string, enabled: boolean, auth: OAuthClientAuth, settings: OAuthClientSettings, };

/**
 * How the client authenticates at the token endpoint. `none` is a public client.
 */
export type OAuthClientAuth = "none" | "client_secret_basic" | "client_secret_post";
export const OAuthClientAuthValues = ["none", "client_secret_basic", "client_secret_post"] as const

export type OAuthClientSettings = { name: string, redirect_uris: Array<string>, flows: Array<OAuthFlow>, scopes: Array<OAuthScope>,
/**
 * Lets a confidential client look up any token of this gateway.
 */
introspection: boolean, };

export type OAuthClients = {
/**
 * None if the public URL of this gateway cannot serve OAuth.
 */
issuer: string | null, clients: Array<OAuthClient>, };

export type OAuthFlow = "authorization_code" | "device_code" | "refresh_token";
export const OAuthFlowValues = ["authorization_code", "device_code", "refresh_token"] as const

export type OAuthScope = "inference" | "models.read";
export const OAuthScopeValues = ["inference", "models.read"] as const

/**
 * Plan, strategy and rewrite IDs the platform expressly offers to one
 * organization. A price that applied to one member must not become a
 * discount that the organization can give to everyone.
 */
export type Offers = {
/**
 * Insert new organization rules before these platform rules.
 * An absent anchor puts new rules after all platform rules.
 */
before_sell: string | null, before_strategy: string | null, before_rewrite: string | null, sell: Array<string>, strategies: Array<string>, rewrites: Array<string>, };

/**
 * Applies to the operation the client calls. Without one the provider uses
 * its native operation, or else the converter's preferred target.
 */
export type OperationRoute = "native" | "disabled" | "local" | { "convert": string };

export type OperationRouteRow = { key: string, operation: string, dialect: string, transport: string, stream: boolean,
/**
 * The gateway answers. This is the default of model lists, and of token
 * counts that the provider has no operation for.
 */
local: boolean,
/**
 * Whether the gateway answers without a route of its own.
 */
default_local: boolean,
/**
 * The provider can serve the operation without a conversion.
 */
native: boolean,
/**
 * Keys accepted by `convert`.
 */
targets: Array<string>,
/**
 * Used without a route of its own.
 */
default_route: OperationRoute,
/**
 * `disabled` also if the configured route has no upstream for the model.
 */
effective: OperationRoute, };

export type OperationRouting = { provider: Provider,
/**
 * An upstream model name. Omit to preview the channel without a model.
 */
model?: string | null, };

/**
 * Missing measurements sort after known values in either direction.
 */
export type Order = { "asc": Expression } | { "desc": Expression };

export type Organization = { id: string, name: string, enabled: boolean, };

/**
 * Reading omits the sections closed to the caller. Replacing keeps omitted
 * sections, and replaces the others as a whole.
 */
export type OrganizationRules = { permissions?: Array<PolicyRule<Permission, Condition>>, management?: Array<PolicyRule<Permission, ManagementCondition>>, strategies?: Array<PolicyRule<string, Condition>>, rewrites?: Array<PolicyRule<Array<string>, Condition>>, sell?: Array<PolicyRule<string, Condition>>, limits?: Array<PolicyRule<LimitSide, Condition>>,
/**
 * By the ID of an entry in `limits`.
 */
constraints: { [key in string]: Constraint }, };

export type Outcome = "in_progress" | "succeeded" | "failed" | "cancelled";
export const OutcomeValues = ["in_progress", "succeeded", "failed", "cancelled"] as const

export type Page<T> = { items: Array<T>, next_cursor: string | null, };

export type PathStep = number | string;

export type PendingFilter = { side?: LedgerSide | null, state?: LedgerState | null, before_ms?: number | null, before_id?: string | null, limit?: number | null, };

export type Permission = { effect: Effect, priority: number, };

export type PermissionMatch = { rule: string, effect: Effect, priority: number, };

export type PolicyRule<T, W = Condition> = { id: string,
/**
 * The organization that maintains this rule, within what the platform delegated to it.
 */
managed_by?: string, disabled: boolean, when: W, then: T, };

export type PolicyRules = { revision: number, groups: GroupConfig, ceilings: { [key in string]: Ceiling }, visibility: Visibility, delegations: Array<Delegation>, permissions: Array<PolicyRule<Permission, Condition>>, management: Array<PolicyRule<Permission, ManagementCondition>>,
/**
 * Scheduling policy IDs, first match wins.
 */
strategies: Array<PolicyRule<string, Condition>>,
/**
 * Rewrite rule IDs, every match applies in order.
 */
rewrites: Array<PolicyRule<Array<string>, Condition>>,
/**
 * Price plan IDs, first match wins.
 */
sell: Array<PolicyRule<string, Condition>>, cost: Array<PolicyRule<string, Condition>>, limits: Array<PolicyRule<LimitSide, Condition>>, };

/**
 * A detail such as reasoning is taken out of its total only if it has a price
 * of its own. An explicit zero is free. A request fee is a price for
 * [`Metric::Requests`], counted once per unit unless the usage has a number.
 */
export type Price = { metric: Metric, when: PriceCondition, rate: PriceRate,
/**
 * The number of units the rate buys, such as 1000000.
 */
per: number,
/**
 * Quantities are rounded up to a multiple of this.
 */
increment: number | null, };

/**
 * Applies to the listed metrics only, or to all without a list.
 */
export type PriceAdjustment = { when: PriceCondition, metrics: Array<Metric> | null, multiplier: Factor, };

export type PriceBand = { from: number, nanos: number, };

export type PriceBook = { currency: string, settlement: PriceSettlement,
/**
 * Amounts value a subscription's use and were not paid per call.
 */
subscription: boolean,
/**
 * The first card covering the model and operation is used.
 */
cards: Array<PriceCard>, };

/**
 * Models are public product IDs in a sell book and native IDs in a cost book.
 * An absent list covers everything, an empty one nothing.
 */
export type PriceCard = { models: Array<string> | null, operations: Array<string> | null,
/**
 * The first match for a metric is used, so exceptions come first.
 */
prices: Array<Price>,
/**
 * Every match is applied.
 */
adjustments: Array<PriceAdjustment>,
/**
 * Lowest total of a unit, in nanos, after adjustments.
 */
minimum: number,
/**
 * What `min_context` counts.
 */
context: Array<Metric>, mixed_cache: MixedCache, };

export type PriceCardRef = { book: PriceVersion, index: number, };

/**
 * All given conditions must hold. An unknown value matches none.
 */
export type PriceCondition = { service_tiers: Array<string> | null, sizes: Array<string> | null, qualities: Array<string> | null, min_context: number | null, };

export type PriceFact = { value: string, source: PriceFactSource, };

export type PriceFactSource = "agreed" | "reported" | "requested";
export const PriceFactSourceValues = ["agreed", "reported", "requested"] as const

/**
 * The position of the price in the quoted card or in the plan's overrides.
 */
export type PriceOrigin = { "card": number } | { "plan": number };

export type PricePlan = "free" | "statistics_only" | { "per_request": Money } | { "book": { book: string,
/**
 * Applied on top of the card's own adjustments.
 */
adjustments: Array<PriceAdjustment>,
/**
 * Final prices that go before the card's and are never adjusted.
 */
overrides: Array<Price>,
/**
 * Replaces the card's minimum.
 */
minimum: number | null, } } | { "resale": { currency: string, settlement: PriceSettlement,
/**
 * The kinds of upstream work passed on. Others are not billed.
 */
includes: Array<string>, allocation: Allocation, multiplier: Factor,
/**
 * Added once per request, in nanos.
 */
request_fee: number, } };

/**
 * The formula fixed at first dispatch. Keep it with the request and keep the
 * versions it names loadable for as long as the request may be settled.
 */
export type PriceQuote = { plan: PriceVersion, card: PriceCardRef | null, };

/**
 * Prices in nanos. Bands ascend from zero.
 */
export type PriceRate = { "flat": number } | { "whole": Array<PriceBand> } | { "graduated": Array<PriceBand> };

/**
 * The total of one unit is rounded once, to a multiple of `quantum` nanos.
 */
export type PriceSettlement = { quantum: number, rounding: Rounding, };

/**
 * The values the conditions were matched against.
 */
export type PriceSpecs = { service_tier: PriceFact | null, size: PriceFact | null, quality: PriceFact | null, context: number, };

export type PriceVersion = { id: string, version: number, };

export type ProfileView = { provider_id: string, name: string, channel: string, credential_ids: Array<string>, base_url: string | null, endpoints: { [key in string]: string }, token_url: string | null,
/**
 * Credentials are plain keys or OAuth JSON instead of vendor accounts.
 */
generic: boolean, setup_network: NetworkBinding | null, websocket: boolean, services: Services, settings: { [key in string]: SettingValue }, advanced: { [key in string]: JsonValue }, redacted: Array<string>, };

export type Provider = { id: string, name: string, enabled: boolean, channel: string, pool: string, network?: NetworkBinding, timeouts?: ProviderTimeouts, weight: number | null,
/**
 * How a credential is picked. Follows the scheduling policy if omitted.
 */
credential_strategy?: CredentialStrategy,
/**
 * Send the reasoning of earlier turns that a request carries. Enabled if
 * omitted.
 */
forward_thinking?: boolean, credentials: Array<CredentialRef>,
/**
 * Native model by public product. Other products never reach this provider.
 */
models: { [key in string]: string },
/**
 * Tiers, weights and further native models, by public product in `models`.
 */
model_routes?: { [key in string]: ModelRoute },
/**
 * Publish models that the vendor newly lists under their own names.
 * Existing entries are never changed or removed.
 */
sync_models?: boolean,
/**
 * How client operations are served, by operation key. An empty map uses
 * every default. Only a provider without the map takes over the routing
 * of a connection from before it existed.
 */
operation_routes?: { [key in string]: OperationRoute },
/**
 * Connection and channel parameters registered by the host under this
 * name. Secrets belong to the credential store, never to this document.
 */
profile: string | null, };

export type ProviderMember = { "id": string } | { "channel": string };

export type ProviderSummary = { id: string, name: string, channel: string, enabled: boolean, };

export type ProviderTimeouts = { deadline_secs?: number, stream_idle_secs?: number, attempts?: number, };

export type ProxyRef = { revision: number, address: string, };

export type Publish<T> = { expected_revision: number, value: T, reason: string, };

export type QuotaAllowance = { used: string | null, limit: string | null, remaining: string | null,
/**
 * From 0 to 100.
 */
used_percent: string | null, unlimited: boolean | null, unit: string | null, period_start_ms: number | null, period_end_ms: number | null, reset_behavior: QuotaResetBehavior, };

export type QuotaBreakdownRow = { key: string, label: string | null, percent: string, };

export type QuotaEntry = { id: string, source_id: string, label: string | null, subject: QuotaSubject, model_scope: QuotaModels, value: QuotaValue, };

export type QuotaModels = "all" | { "models": Array<string> } | { "except_models": Array<string> } | { "model_prefixes": Array<string> } | "unknown";

export type QuotaResetBehavior = "periodic" | "recovering" | "expiring" | "unknown";
export const QuotaResetBehaviorValues = ["periodic", "recovering", "expiring", "unknown"] as const

export type QuotaScope = "shared" | "personal" | "organization" | "member" | "user" | "key" | "provider" | "credential" | "account";
export const QuotaScopeValues = ["shared", "personal", "organization", "member", "user", "key", "provider", "credential", "account"] as const

/**
 * What the vendor reports, in its own units. Quantities are decimal strings,
 * and None means unreported, never zero.
 */
export type QuotaSnapshot = { observed_at_ms: number, entries: Array<QuotaEntry>, };

export type QuotaSubject = "account" | "organization" | "project" | "key" | "unknown";
export const QuotaSubjectValues = ["account", "organization", "project", "key", "unknown"] as const

export type QuotaValue = { "kind": "window" } & QuotaAllowance | { "kind": "rate_limit" } & QuotaAllowance | { "kind": "budget" } & QuotaAllowance | { "kind": "balance", remaining: string | null, unit: string | null, } | { "kind": "breakdown", rows: Array<QuotaBreakdownRow>, };

/**
 * One limit as reported by the provider. Limits with separate allowances,
 * such as the weekly windows of two model families, need separate dimensions.
 */
export type Reading = { kind: ReadingKind, dimension: string, scope: LimitScope, window_secs: number | null, level: Level,
/**
 * The provider's own verdict. None derives it from `level`.
 */
exhausted: boolean | null, end: LimitEnd | null,
/**
 * The channel confirms that paid balance can extend this limit.
 */
overage: boolean, source: ReadingSource,
/**
 * When the exchange behind the reading was sent and answered.
 */
sent_at_ms: number, received_at_ms: number, };

export type ReadingKind = "allowance" | "rate";
export const ReadingKindValues = ["allowance", "rate"] as const

export type ReadingSource = "headers" | "query" | "refusal";
export const ReadingSourceValues = ["headers", "query", "refusal"] as const

/**
 * Text that went through a [`Redactor`].
 */
export type Redacted = string;

/**
 * Names one listed option. The caller chooses `request_id` once per intended
 * redemption.
 */
export type Redeem = { request_id: string, program: string, grant_id?: string | null, };

export type Redeemed = { outcome: ResetOutcome, reason: string | null, windows_reset: number | null,
/**
 * None means every window.
 */
clears: Array<string> | null, };

export type ReplaceKey = { name: string, policy_id: string | null, expires_at_ms: number | null, };

/**
 * Hints from the effective request. Requested parameters never count as consumption.
 */
export type RequestFacts = { model: string | null, service_tier: string | null, size: string | null, quality: string | null, count: number | null, seconds: number | null, dimensions: number | null,
/**
 * Unicode scalar count of the speech input, independent of reported tokens.
 */
input_characters: number | null, };

export type ResetOption = { program: string, grant_id: string | null, title: string | null, description: string | null, label: string | null, available_count: number | null, expires_at_ms: number | null, next_available_at_ms: number | null, usable: boolean, ineligible_reason: string | null, clears: Array<string>, scope_labels: Array<string>, };

export type ResetOutcome = "reset" | "nothing_to_reset" | "no_credit" | "already_redeemed" | "ineligible" | "unavailable" | "cooldown";
export const ResetOutcomeValues = ["reset", "nothing_to_reset", "no_credit", "already_redeemed", "ineligible", "unavailable", "cooldown"] as const

export type Resets = { available_count: number | null, expires_at_ms: number | null, credit_expirations_ms: Array<number | null>, options: Array<ResetOption>, };

export type Resources = "own" | "organization" | { "organizations": Array<string> } | "all";

/**
 * All thresholds are optional. Age is measured from completion in seconds.
 */
export type Retention = { bodies_secs: number | null, records_secs: number | null, usage_secs: number | null, max_body_bytes: number | null,
/**
 * Only configure when the host enforces a maximum connection lifetime.
 * This must exceed that lifetime and the longest possible writer delay.
 */
abandoned_after_secs: number | null, };

/**
 * Native transport retries. Default restores each backend's safe protocol-NACK
 * retries (currently at most two); it does not add status-code/business retries.
 */
export type RetryPolicy = "never" | "default";
export const RetryPolicyValues = ["never", "default"] as const

export type RewriteAction = { "set": JsonValue } | { "replace": { from: JsonValue, to: JsonValue, } } | { "replace_match": { pattern: string, with: string, } } | { "insert": JsonValue } | "remove" | "capture" | { "set_from": string } | { "restore": string };

export type RewriteEdit = { when?: Expression, target: RewriteTarget, action: RewriteAction, };

/**
 * The shape of the rule determines which directions participate.
 */
export type RewriteRule = { name: string, request: RewriteEdit, } | { name: string, response: RewriteEdit, };

export type RewriteTarget = { "json": { path: string, event: string | null, } } | { "header": string } | { "query": string };

export type Role = "owner" | "admin" | "billing" | "member";
export const RoleValues = ["owner", "admin", "billing", "member"] as const

export type Rollback = { expected_revision: number, source_revision: number, reason: string, };

export type RotateCredential = { channel?: string | null, secret?: string | null, auth_kind?: string | null, fields?: { [key in string]: string } | null, expected_version: number, };

export type RotatedKey = { secret: string, };

export type Rounding = "down" | "up" | "half_up" | "half_even";
export const RoundingValues = ["down", "up", "half_up", "half_even"] as const

export type RuleKind = "permission" | "strategy" | "rewrite" | "sell" | "cost" | "caller_limit" | "upstream_limit";
export const RuleKindValues = ["permission", "strategy", "rewrite", "sell", "cost", "caller_limit", "upstream_limit"] as const

export type RulePlan = { rule: string, plan: string, };

export type RuleSet = { id: string, name: string, enabled: boolean,
/**
 * Rewrite names in execution order.
 */
rewrites: Array<string>, };

export type RuleSetBinding = { rule_set: string, enabled: boolean, };

export type SaveProfile = { provider_id: string, source?: string | null, channel: string, credential_ids: Array<string>, base_url?: string | null,
/**
 * Full URLs by operation key. Omitted URLs keep the previous ones.
 */
endpoints?: { [key in string]: string } | null,
/**
 * Omitted keeps the previous URL, null removes it.
 */
token_url?: string | null, setup_network?: NetworkBinding | null, websocket: boolean, services: Services, settings: { [key in string]: SettingValue }, advanced: { [key in string]: JsonValue },
/**
 * Masked values survive an edit unless explicitly removed here.
 */
clear: Array<string>, };

export type SaveProxy = { url: string, };

/**
 * Evaluate rules in order, then use the explicit default.
 */
export type SchedulingPolicy = { rules: Array<SchedulingRule>, default: Strategy, };

export type SchedulingRule = { name: string, when: Expression, strategy: Strategy, };

export type Select = "first" | "round_robin" | "random" | "weighted_random";
export const SelectValues = ["first", "round_robin", "random", "weighted_random"] as const

export type Selection = { filter: Expression | null, order: Array<Order>, select: Select, };

/**
 * Omit both `ids` and `groups` to select everything. An explicit empty list selects nothing.
 */
export type Selector<T = string> = { ids?: Array<T>, groups?: Array<string>, exclude: Exclude<T>, };

/**
 * Which vendor CLI routes callers may use beside model calls.
 */
export type Services = "off" | "read" | "full";
export const ServicesValues = ["off", "read", "full"] as const

export type Session = { token: string, expires_at_ms: number, user_id: string, administrator: boolean, };

export type SetEnabled = { enabled: boolean, };

export type SetModelFacts = { provider: string, model: string,
/**
 * Replaces what the operator set before.
 */
own: Record<string, unknown>, };

export type SetPaidUsage = { allowed: boolean, };

export type SettingValue = string | number | boolean | Array<string> | { [key in string]: string } | { [key in string]: Array<string> };

export type SideCapture = { metadata: boolean,
/**
 * Without `metadata`, bodies are attached to a record reduced by
 * [`Record::without_metadata`](crate::Record::without_metadata).
 */
body: boolean, };

export type SignInPassword = { username: string, password: string, };

export type SocketUnit = { "kind": "response", id: string | null, stream_id: string | null, } | { "kind": "transcription", item_id: string, content_index: number, } | { "kind": "decision", id: string, } | { "kind": "turn", ordinal: number, } | { "kind": "session", id: string | null, };

export type Stage = "authentication" | "admission" | "scheduling" | "conversion" | "request_rewrite" | "channel" | "connect" | "upload" | "response_head" | "download" | "response_rewrite" | "web_socket" | "settlement";
export const StageValues = ["authentication", "admission", "scheduling", "conversion", "request_rewrite", "channel", "connect", "upload", "response_head", "download", "response_rewrite", "web_socket", "settlement"] as const

export type StartLogin = { flow: LoginRequest, expected_version?: number | null, };

export type Strategy = { pools: Array<string>, prefer_session: boolean, providers: Selection, credentials: Selection, on_capacity: Capacity, on_failure: Fallback, };

export type Timing = { sent_at_ms: number | null, headers_at_ms: number | null, first_output_at_ms: number | null, last_output_at_ms: number | null, };

export type TokenizerConfig = { auto_download: boolean,
/**
 * Hugging Face Hub or a trusted compatible mirror.
 */
endpoint: string | null, models: { [key in string]: VocabularySource }, };

export type Trace = { events: Array<TraceEvent>, omitted: number, };

export type TraceAction = { "action": "authenticated" } | { "action": "selected" } | { "action": "rewrite", rule: Redacted, } | { "action": "converted", step: Redacted, } | { "action": "retry", reason: ErrorKind, } | { "action": "completed" } | { "action": "failed", reason: ErrorKind, };

export type TraceEvent = { at_ms: number, stage: Stage, action: TraceAction, };

export type Traffic = { request_bytes: number, response_bytes: number, };

/**
 * The first entry of `permissions`, `prices` and `costs` decides. The others
 * match but are covered by it.
 */
export type TrialOutcome = { allowed: boolean,
/**
 * Denied by the visibility of an object, whatever the permissions say.
 */
restricted?: boolean, permissions?: Array<PermissionMatch>, prices?: Array<RulePlan>, simulated_sale?: { Ok : Charge } | { Err : string }, costs?: Array<RulePlan>, caller_limits?: Array<string>, upstream_limits?: Array<string>, rewrites?: Array<string>, };

/**
 * Fields the user may not see are absent.
 */
export type TrialReport = { revision: number, strategies?: Array<RulePlan>, limits?: Array<string>,
/**
 * In the order of the request.
 */
candidates: Array<TrialOutcome>, };

export type TrialRequest = {
/**
 * The selected account by default. Others take `manage_permissions`.
 */
account?: Account | null, key_id?: string | null, operation: string, public_model?: string | null, candidates: Array<TrialTarget>,
/**
 * Optional simulated usage in the public model's units.
 */
delivered?: Usage | null, };

export type TrialTarget = { provider: string, channel: string, upstream_model?: string | null,
/**
 * Takes `manage_credentials`. Costs and upstream limits depend on it.
 */
credential?: string | null, };

export type Upstream = { credential_id: string, enabled: boolean,
/**
 * Why the current secret stopped working for good.
 */
invalid: string | null, failures: Array<UpstreamFailure>, limits: Array<UpstreamLimit>, };

export type UpstreamFailure = { retry_at_ms: number | null, operation: string, model: string | null, streak: number, failed_at_ms: number, };

export type UpstreamLimit = {
/**
 * The limit belongs to an account that credentials may share.
 */
shared: boolean, reading: Reading,
/**
 * Set while the limit stops requests in its scope under the active policy.
 */
block: LimitBlock | null, conflict: boolean, check_at_ms: number | null, };

export type UpstreamMember = { provider: string, model: ModelMember, };

export type UpstreamModel = { provider: string, model: string, };

export type Usage = { request: RequestFacts, response_model: string | null, actual_service_tier: string | null, actual_size: string | null, actual_quality: string | null,
/**
 * Video results are snapshots. Settle once per provider/credential/job, never per poll.
 */
video_job_id: string | null,
/**
 * Absent keys are unknown. An explicit zero is a measurement.
 */
quantities: { [key in Metric]?: number },
/**
 * Provider evidence outside the billable metric set. Decimal amounts
 * remain strings, so display does not round or reprice them.
 */
reported: { [key in string]: string }, completeness: Completeness, };

export type UsageFilter = { upstream_id?: string | null, downstream_id?: string | null, tier?: string | null, user_id?: string | null, key_id?: string | null, operation?: string | null, model?: string | null, provider?: string | null, credential_id?: string | null, from_ms?: number | null, until_ms?: number | null, before_ms?: number | null, before_id?: string | null, limit?: number | null, };

/**
 * The final usage of one upstream exchange, or of one unit on an upstream
 * WebSocket. It does not depend on logs being enabled or kept.
 */
export type UsageRecord = {
/**
 * Chosen by the host and the same when a save is retried.
 */
id: string, upstream_id: string,
/**
 * A set. Queries return it sorted.
 */
downstream_ids: Array<string>, identity: Identity, provider: string, credential_id: string, operation: string, model: string | null, attempt: Attempt | null, started_at_ms: number, ended_at_ms: number, timing: Timing, unit: SocketUnit | null, usage: Usage, exchanges?: Array<VendorExchange>, };

/**
 * A physical HTTP call made inside a vendor operation. Keep this evidence
 * separate from the normalized usage used to settle the enclosing attempt.
 * URLs, headers and bodies are deliberately absent.
 */
export type VendorExchange = { method: string, dialect: string | null, status: number | null, started_at_ms: number, headers_at_ms: number | null, ended_at_ms: number | null, response_bytes: number, complete: boolean, quantities: { [key in Metric]?: number }, completeness: Completeness | null, };

export type VendorModel = {
/**
 * The name that requests to this vendor use.
 */
id: string,
/**
 * The vendor's display name if it differs from the ID.
 */
label: string | null, };

export type VendorModels = { models: Array<VendorModel>, next_cursor: string | null, };

export type VendorModelsPage = {
/**
 * `next_cursor` of the previous page.
 */
cursor?: string | null, };

export type Versioned<T> = { revision: number, value: T, };

/**
 * Restricted objects by ID. Unlisted objects are only subject to permission rules.
 */
export type Visibility = { public_models: { [key in string]: Audience }, providers: { [key in string]: Audience }, credentials: { [key in string]: Audience }, };

export type VocabularySource = { repo: string, revision: string | null, filename: string | null, };
