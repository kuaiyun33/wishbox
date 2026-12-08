/** 豆包媒体网关 MCP 协议元数据、12 个标准工具完整文档、实战教程与多客户端配置片段生成器。 */

export type McpToolCategory = "image" | "video" | "audio" | "voice" | "ops";
export type McpTone = "blue" | "teal" | "purple" | "rose" | "amber" | "green";
export type McpSnippetFormat = "json" | "toml" | "vscode" | "claude-cli";
export type AgentInstallTarget =
  | "auto"
  | "antigravity"
  | "codex"
  | "claude_code"
  | "claude_desktop"
  | "cursor"
  | "vscode";

export interface AgentInstallTargetOption {
  id: AgentInstallTarget;
  label: string;
  serverName: string;
  configPath: string;
  formatLabel: string;
  reloadHint: string;
}

export interface McpRuntimePaths {
  nodeBin?: string;
  mcpScriptPath?: string;
  cliScriptPath?: string;
  dataDir?: string;
  baseUrl?: string;
  gatewayPort?: number;
  cdpPort?: number;
}

export interface McpClientGuideMeta {
  format: "json" | "toml" | "vscode";
  formatLabel: string;
  reloadHint: string;
  note: string;
}

export interface McpToolParamDoc {
  name: string;
  type: string;
  required?: boolean;
  defaultValue?: string;
  enumValues?: readonly string[];
  description: string;
}

export interface McpToolReturnDoc {
  field: string;
  description: string;
}

export interface McpToolDoc {
  name: string;
  title: string;
  category: McpToolCategory;
  categoryLabel: string;
  tone: McpTone;
  channelLabel: string;
  costLabel: string;
  readOnly?: boolean;
  summary: string;
  details: string;
  params: readonly McpToolParamDoc[];
  exampleArgs: Record<string, unknown>;
  promptExample: string;
  returns: readonly McpToolReturnDoc[];
}

export interface McpTutorialStep {
  id: string;
  badge: string;
  tone: McpTone;
  title: string;
  scenario: string;
  flow: readonly string[];
  promptTemplate: string;
  toolName: string;
  toolArgs: Record<string, unknown>;
  tips: readonly string[];
}

export interface HttpRouteDoc {
  method: "GET" | "POST";
  path: string;
  summary: string;
  note: string;
}

export interface EnvVarDoc {
  name: string;
  defaultValue: string;
  description: string;
}

export interface ErrorCodeDoc {
  code: string;
  retryable: boolean;
  meaning: string;
  action: string;
}

export interface FaqItemDoc {
  question: string;
  answer: string;
}

/** 与 `src-tauri/resources/doubao-media/mcp_server.mjs` 对齐的服务端协议信息。 */
export const MCP_SERVER_META = {
  name: "doubao-media-gateway",
  version: "2.4.0",
  transport: "stdio",
  protocol: "JSON-RPC 2.0",
  defaultProtocolVersion: "2025-03-26",
  defaultGatewayPort: 27613,
  defaultCdpPort: 9226,
  toolCount: 12,
  backupSuffix: ".wishbox.backup",
} as const;

/** 6 大支持一键接入的 AI 客户端补充说明（与 `src-tauri/src/doubao_media/mcp_setup.rs` 对应）。 */
export const MCP_CLIENT_GUIDES: Record<string, McpClientGuideMeta> = {
  antigravity: {
    format: "json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "在插件/MCP 面板刷新，或重启 Antigravity 生效",
    note: "同时适用于 Antigravity 桌面端 / IDE 与 agy CLI。",
  },
  codex: {
    format: "toml",
    formatLabel: "TOML · mcp_servers",
    reloadHint: "新开 Codex 会话或重启桌面端即可识别",
    note: "TOML 节点名为 doubao_media（下划线），保留原配置注释与其他表项。",
  },
  claude_code: {
    format: "json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "重新启动 claude 命令行会话，可用 /mcp 查看状态",
    note: "写入用户级 ~/.claude.json，跨项目全局可用。",
  },
  claude_desktop: {
    format: "json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "使用 ⌘Q 完全退出 Claude Desktop 后重新打开",
    note: "安装后在输入框工具菜单中可看到 12 个 doubao_* 工具。",
  },
  cursor: {
    format: "json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "在 Cursor Settings → MCP 点击刷新按钮或重启窗口",
    note: "写入全局 ~/.cursor/mcp.json，Agent 模式下可直接调用。",
  },
  vscode: {
    format: "vscode",
    formatLabel: "JSON · servers",
    reloadHint: "在命令面板执行 MCP: List Servers 启动或重载服务",
    note: "遵循 VS Code 用户级 mcp.json 规范，自动附带 type: \"stdio\"。",
  },
};

export function resolveClientGuide(clientId: string): McpClientGuideMeta {
  return (
    MCP_CLIENT_GUIDES[clientId] ?? {
      format: "json",
      formatLabel: "JSON · mcpServers",
      reloadHint: "保存后重启对应客户端即可生效",
      note: "标准 Stdio MCP 客户端配置。",
    }
  );
}

function escapeShellDoubleQuoted(value: string): string {
  return value.replace(/([\\"$`])/g, "\\$1");
}

function normalizePaths(input: McpRuntimePaths = {}) {
  const port = input.gatewayPort || MCP_SERVER_META.defaultGatewayPort;
  const cdpPort = input.cdpPort || MCP_SERVER_META.defaultCdpPort;
  return {
    nodeBin: input.nodeBin?.trim() || "node",
    mcpScriptPath: input.mcpScriptPath?.trim() || "mcp_server.mjs",
    cliScriptPath: input.cliScriptPath?.trim() || "media_cli.mjs",
    dataDir: input.dataDir?.trim() || "~/Library/Application Support/app.wishbox.desktop/doubao-media",
    baseUrl: input.baseUrl?.trim() || `http://127.0.0.1:${port}`,
    gatewayPort: port,
    cdpPort,
  };
}

/** 通用 `mcpServers` JSON 配置（Antigravity / Claude Code / Claude Desktop / Cursor / 其他标准客户端）。 */
export function buildManualMcpJson(input: McpRuntimePaths = {}, serverName = "doubao-media"): string {
  const p = normalizePaths(input);
  return JSON.stringify(
    {
      mcpServers: {
        [serverName]: {
          command: p.nodeBin,
          args: [p.mcpScriptPath],
          env: {
            DOUBAO_MEDIA_DATA_DIR: p.dataDir,
          },
        },
      },
    },
    null,
    2,
  );
}

/** VS Code 用户级 `mcp.json` 配置（根节点为 `servers` 且带 `type: "stdio"`）。 */
export function buildVsCodeMcpJson(input: McpRuntimePaths = {}, serverName = "doubao-media"): string {
  const p = normalizePaths(input);
  return JSON.stringify(
    {
      servers: {
        [serverName]: {
          type: "stdio",
          command: p.nodeBin,
          args: [p.mcpScriptPath],
          env: {
            DOUBAO_MEDIA_DATA_DIR: p.dataDir,
          },
        },
      },
    },
    null,
    2,
  );
}

/** Codex `~/.codex/config.toml` TOML 配置片段。 */
export function buildCodexToml(input: McpRuntimePaths = {}, serverName = "doubao_media"): string {
  const p = normalizePaths(input);
  return [
    `[mcp_servers.${serverName}]`,
    `command = ${JSON.stringify(p.nodeBin)}`,
    `args = [${JSON.stringify(p.mcpScriptPath)}]`,
    `env = { DOUBAO_MEDIA_DATA_DIR = ${JSON.stringify(p.dataDir)} }`,
  ].join("\n");
}

/** Claude Code 命令行一键添加指令。 */
export function buildClaudeCliCommand(input: McpRuntimePaths = {}, serverName = "doubao-media"): string {
  const p = normalizePaths(input);
  return [
    `claude mcp add ${serverName} -s user \\`,
    `  -e DOUBAO_MEDIA_DATA_DIR="${escapeShellDoubleQuoted(p.dataDir)}" \\`,
    `  -- "${escapeShellDoubleQuoted(p.nodeBin)}" "${escapeShellDoubleQuoted(p.mcpScriptPath)}"`,
  ].join("\n");
}

/** 按指定格式或客户端 ID 生成对应的配置片段。 */
export function buildMcpSnippet(format: McpSnippetFormat, input: McpRuntimePaths = {}): string {
  if (format === "toml") return buildCodexToml(input);
  if (format === "vscode") return buildVsCodeMcpJson(input);
  if (format === "claude-cli") return buildClaudeCliCommand(input);
  return buildManualMcpJson(input);
}

export function buildMcpClientSnippet(
  clientId: string,
  serverName: string,
  input: McpRuntimePaths = {},
): string {
  const guide = resolveClientGuide(clientId);
  if (guide.format === "toml") return buildCodexToml(input, serverName || "doubao_media");
  if (guide.format === "vscode") return buildVsCodeMcpJson(input, serverName || "doubao-media");
  return buildManualMcpJson(input, serverName || "doubao-media");
}

/** OpenAI 兼容本地 HTTP API 的 `curl` 示例。 */
export function buildCurlSnippet(input: McpRuntimePaths = {}): string {
  const p = normalizePaths(input);
  return `# 1. 免费透明底生图（Seedream 5.5）
curl -X POST ${p.baseUrl}/v1/images/generations \\
  -H "Content-Type: application/json" \\
  -d '{"prompt":"可爱微缩盲盒公仔，纯透明背景","ratio":"3:4","transparent":true}'

# 2. 免费无水印视频生成（Seedance 2.0 Mini / Fast）
curl -X POST ${p.baseUrl}/v1/videos/generations \\
  -H "Content-Type: application/json" \\
  -d '{"prompt":"秋叶在微风中缓缓飘落平静水面，激起柔和涟漪，电影质感","model":"seedance-2.0-mini","ratio":"16:9","duration_seconds":5}'

# 3. 本地零依赖 SFX 音效
curl -X POST ${p.baseUrl}/v1/audio/generations \\
  -H "Content-Type: application/json" \\
  -d '{"provider":"local-sfx","preset":"box_open_pop","output_format":"wav"}'

# 4. 角色语音合成（优先 TTS 2.0/3.0，自动回退方舟 speaker://）
curl -X POST ${p.baseUrl}/v1/audio/speech \\
  -H "Content-Type: application/json" \\
  -d '{"input":"欢迎来到随心百宝！","voice":"atelier_host","output_format":"wav"}'`;
}

/** 免常驻 CLI 示例命令（全命令输出标准 JSON）。 */
export function buildCliSnippet(input: McpRuntimePaths = {}): string {
  const p = normalizePaths(input);
  const node = escapeShellDoubleQuoted(p.nodeBin);
  const cli = escapeShellDoubleQuoted(p.cliScriptPath);
  const dataDir = escapeShellDoubleQuoted(p.dataDir);
  return `export DOUBAO_MEDIA_DATA_DIR="${dataDir}"
"${node}" "${cli}" health
"${node}" "${cli}" image --prompt "一只可颂柴犬盲盒，透明背景" --ratio 1:1 --transparent
"${node}" "${cli}" video --prompt "秋叶缓缓飘落水面激起涟漪，电影质感" --model seedance-2.0-mini --ratio 16:9 --duration 5 --out /tmp/leaf.mp4
"${node}" "${cli}" sfx --preset rarity_secret --provider local-sfx --out /tmp/ssr.wav
"${node}" "${cli}" voices`;
}

/** 在终端直接验证 Stdio MCP 握手与 tools/list 的一行冒烟命令。 */
export function buildMcpSmokeCommand(input: McpRuntimePaths = {}): string {
  const p = normalizePaths(input);
  const node = escapeShellDoubleQuoted(p.nodeBin);
  const script = escapeShellDoubleQuoted(p.mcpScriptPath);
  const dataDir = escapeShellDoubleQuoted(p.dataDir);
  return `printf '%s\\n%s\\n' \\
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"smoke","version":"1.0"}}}' \\
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \\
| DOUBAO_MEDIA_DATA_DIR="${dataDir}" "${node}" "${script}"`;
}

/** 可供用户直接选择生成的「让 Agent 自动安装」目标列表（与 `mcp_setup.rs` 路径保持一致）。 */
export const AGENT_INSTALL_TARGETS: readonly AgentInstallTargetOption[] = [
  {
    id: "auto",
    label: "通用自动识别",
    serverName: "doubao-media / doubao_media",
    configPath: "由 Agent 根据自身运行环境自动选择对应配置文件",
    formatLabel: "JSON / TOML 自动匹配",
    reloadHint: "完成后告知用户是否需要刷新 MCP 列表或重启客户端",
  },
  {
    id: "antigravity",
    label: "Antigravity",
    serverName: "doubao-media",
    configPath: "~/.gemini/config/mcp_config.json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "在插件/MCP 面板刷新，或重启 Antigravity 生效",
  },
  {
    id: "codex",
    label: "Codex",
    serverName: "doubao_media",
    configPath: "~/.codex/config.toml",
    formatLabel: "TOML · mcp_servers",
    reloadHint: "新开 Codex 会话或重启桌面端即可识别",
  },
  {
    id: "claude_code",
    label: "Claude Code",
    serverName: "doubao-media",
    configPath: "~/.claude.json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "重启 claude 会话，执行 /mcp 确认已连接",
  },
  {
    id: "claude_desktop",
    label: "Claude Desktop",
    serverName: "doubao-media",
    configPath: "~/Library/Application Support/Claude/claude_desktop_config.json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "使用 ⌘Q 完全退出 Claude Desktop 后重新打开",
  },
  {
    id: "cursor",
    label: "Cursor",
    serverName: "doubao-media",
    configPath: "~/.cursor/mcp.json",
    formatLabel: "JSON · mcpServers",
    reloadHint: "在 Cursor Settings → MCP 点击刷新按钮或重启窗口",
  },
  {
    id: "vscode",
    label: "VS Code",
    serverName: "doubao-media",
    configPath: "~/Library/Application Support/Code/User/mcp.json",
    formatLabel: "JSON · servers",
    reloadHint: "在命令面板运行 MCP: List Servers 启动或重载服务",
  },
];

export interface AgentInstallPromptOptions {
  target?: AgentInstallTarget;
  /** 可选：优先使用后端 `McpClientStatus.configPath` 返回的真实绝对路径。 */
  configPathOverride?: string;
  /** 是否在提示词末尾附带项目协作规范，让 Agent 一并写入 AGENTS.md / CLAUDE.md。 */
  includeUsageRules?: boolean;
}

/** 生成可直接发送给任意 AI Agent 的自包含自动安装提示词（自动填入本机真实路径、备份规则与冒烟验证）。 */
export function buildAgentAutoInstallPrompt(
  input: McpRuntimePaths = {},
  options: AgentInstallPromptOptions = {},
): string {
  const p = normalizePaths(input);
  const targetId = options.target ?? "auto";
  const meta = AGENT_INSTALL_TARGETS.find((item) => item.id === targetId) ?? AGENT_INSTALL_TARGETS[0];
  const resolvedPath = options.configPathOverride?.trim() || meta.configPath;
  const smokeCmd = buildMcpSmokeCommand(input);

  const lines: string[] = [
    targetId === "auto"
      ? "请帮我自动安装并验证「随心百宝 · 豆包媒体网关（doubao-media-gateway）」本地 Stdio MCP 服务。"
      : `请帮我为 ${meta.label} 自动安装并验证「随心百宝 · 豆包媒体网关（doubao-media-gateway）」本地 Stdio MCP 服务。`,
    "",
    "### 本机真实运行参数（请原样使用，不要猜测或改动路径）",
    `- Node.js 可执行文件：\`${p.nodeBin}\`（要求 v22+）`,
    `- MCP 脚本路径：\`${p.mcpScriptPath}\``,
    `- 数据目录（\`DOUBAO_MEDIA_DATA_DIR\`）：\`${p.dataDir}\``,
    `- 本地 HTTP 网关（可选常驻，离线自动直连）：\`${p.baseUrl}\`（隔离工位 CDP 端口 \`${p.cdpPort}\`）`,
    "- 传输方式：`stdio`（JSON-RPC 2.0，零外部依赖，日志输出到 stderr）",
    "",
    "### 请严格按以下步骤执行",
    "1. **检查依赖与路径**：",
    `   - 确认 \`${p.nodeBin}\` 可执行且版本为 Node.js v22+（如不可用请先汇报，不要强行覆盖配置）。`,
    `   - 确认脚本 \`${p.mcpScriptPath}\` 与数据目录 \`${p.dataDir}\` 存在。`,
  ];

  if (targetId === "auto") {
    lines.push(
      "2. **识别当前客户端配置文件**（仅修改你当前所在的客户端，或询问我是否全部写入）：",
      "   - Antigravity：`~/.gemini/config/mcp_config.json`（JSON，根节点 `mcpServers`，服务名 `doubao-media`）",
      "   - Codex：`~/.codex/config.toml`（TOML，表头 `[mcp_servers.doubao_media]`，注意下划线）",
      "   - Claude Code：`~/.claude.json`（JSON，根节点 `mcpServers`，服务名 `doubao-media`，也可使用下方 CLI 命令）",
      "   - Claude Desktop：`~/Library/Application Support/Claude/claude_desktop_config.json`（JSON，`mcpServers.doubao-media`）",
      "   - Cursor：`~/.cursor/mcp.json`（JSON，`mcpServers.doubao-media`）",
      "   - VS Code：`~/Library/Application Support/Code/User/mcp.json`（JSON，根节点 `servers.doubao-media`，需含 `\"type\": \"stdio\"`）",
      "   - 其他兼容 MCP 客户端：按客户端文档将相同 `command`、`args`、`env` 写入对应 Stdio MCP 配置。",
      "3. **首次安全备份（必须）**：",
      "   - 若目标配置文件已存在且同目录尚无 `<原文件名>.wishbox.backup`，先复制一份作为原始备份；若该备份已存在，**绝不覆盖**。",
      "   - 若原配置文件解析失败（JSON/TOML 语法损坏），立即中止并汇报错误，不要盲目覆盖。",
      "4. **无损合并写入配置**（仅新增或更新当前豆包 MCP 条目，保留所有其他 MCP 服务与原有字段/注释）：",
      "   - **通用 JSON 格式（`mcpServers`）**：",
      "```json",
      buildManualMcpJson(input, "doubao-media"),
      "```",
      "   - **Codex TOML 格式（`mcp_servers`）**：",
      "```toml",
      buildCodexToml(input, "doubao_media"),
      "```",
      "   - **VS Code JSON 格式（`servers`）**：",
      "```json",
      buildVsCodeMcpJson(input, "doubao-media"),
      "```",
      "   - **若为 Claude Code，也可直接运行 CLI**：",
      "```bash",
      buildClaudeCliCommand(input, "doubao-media"),
      "```",
    );
  } else {
    const lang = targetId === "codex" ? "toml" : "json";
    const snippet = buildMcpClientSnippet(targetId, meta.serverName, input);
    lines.push(
      `2. **确认目标配置文件**：\`${resolvedPath}\`（若父目录不存在则先创建）。`,
      "3. **首次安全备份（必须）**：",
      "   - 若该文件已存在且同目录尚无 `<原文件名>.wishbox.backup`，先复制一份作为原始备份；若该备份已存在，**绝不覆盖**。",
      "   - 若原文件存在语法错误无法解析，立即中止并提示我修复，不要清空原文件。",
      `4. **无损合并写入**（仅新增或更新 \`${meta.serverName}\`，严禁删除或改动其他 MCP 条目）：`,
      `\`\`\`${lang}`,
      snippet,
      "```",
    );
    if (targetId === "claude_code") {
      lines.push(
        "   - 或直接执行以下 Claude Code CLI 命令（二选一，避免重复配置）：",
        "```bash",
        buildClaudeCliCommand(input, "doubao-media"),
        "```",
      );
    }
  }

  lines.push(
    "5. **校验写入结果与语法合法性**：重新解析目标配置文件，确认 `command`、`args[0]` 与 `env.DOUBAO_MEDIA_DATA_DIR` 完全匹配且无语法错误。",
    "6. **执行 Stdio MCP 握手冒烟测试**（零扣费，验证服务能正常启动并返回全部 12 个 `doubao_*` 工具）：",
    "```bash",
    smokeCmd,
    "```",
    "   - 预期 `stdout` 返回 2 行合法 JSON-RPC 2.0 响应：`id: 1` 包含 `serverInfo.name = \"doubao-media-gateway\"`，`id: 2` 的 `result.tools` 长度为 11。",
  );

  if (options.includeUsageRules) {
    lines.push(
      "7. **同步写入项目协作规范（可选，如当前目录是项目仓库）**：若存在 `AGENTS.md` / `CLAUDE.md`（无则先询问我是否新建），追加以下规范（如已存在同名小节则就地更新，不重复追加）：",
      "```markdown",
      AGENT_RULES_SNIPPET,
      "```",
      "8. **汇报完成结果**：列出修改的文件路径、是否创建了 `.wishbox.backup` 备份、冒烟测试识别到的工具数量，以及下一步生效方式（" +
        meta.reloadHint +
        "）。重载后请提示我调用 `doubao_media_health` 确认生图工位登录态与方舟密钥池状态。",
    );
  } else {
    lines.push(
      "7. **汇报完成结果**：列出修改的文件路径、是否创建了 `.wishbox.backup` 备份、冒烟测试识别到的工具数量，以及下一步生效方式（" +
        meta.reloadHint +
        "）。重载后可调用 `doubao_media_health` 确认隔离豆包工位登录态与方舟密钥池状态（若未启动，可调用 `doubao_service_control` 传 `action: \"start-all\"` 静默拉起）。",
    );
  }

  return lines.join("\n");
}

/** 可直接粘贴到 CLAUDE.md / AGENTS.md / Cursor Rules 的 Agent 协作规范片段。 */
export const AGENT_RULES_SNIPPET = `## 豆包媒体 MCP 使用规范（doubao-media）
- 首次生成素材前先调用 \`doubao_media_health\` 检查工位登录态与密钥池；若服务离线，调用 \`doubao_service_control\`（\`action: "start-all"\`）静默拉起。
- 调用生图、视频、BGM、SFX、配音工具时，**始终传入绝对 \`output_path\`**（或 \`workspace_root\` + 相对 \`output_path\`），确保产物直接落盘到当前项目目录。
- 生成图标、贴图、立绘、Logo 等需要抠图的素材时，显式传入 \`transparent: true\`（或 \`background: "transparent"\`）。
- 生成视频时调用 \`doubao_generate_video\`：免费账号优先选 \`seedance-2.0-mini\`（日常）或 \`seedance-2.0-fast\`（快速），支持 \`4–15\` 秒时长与参考图垫图；默认 \`auto_confirm: true\` 自动确认豆包参数确认步并优先下载无水印 MP4。
- 每次调用 \`doubao_generate_image\` 或 \`doubao_generate_video\` 后记录返回的 \`conversationId\`；后续改色、微调细节、延展画风或视频续接（\`expect_video: true\`）时，优先使用 \`doubao_continue_conversation\` 续接同一会话（多账号池会自动强绑定路由回原创建账号，不跨号串话）。
- 若返回 \`VERIFICATION_REQUIRED\`，请停止重试并提示用户在随心百宝对应账号的前台窗口手动完成人机验证后再继续（切勿绕过验证）。
- 短促清脆的 UI/按钮/反馈音效优先使用 \`doubao_generate_sfx\` 的 \`provider: "local-sfx"\`（离线毫秒级零成本）；拟真 Foley 音效与循环 BGM 走方舟 \`ark\` 通道。
- 配音前先调用 \`doubao_list_voices\` 挑选合适的 14 套官方角色预设，并配合 \`emotion\` 参数描述表演语气。`;

/** 12 个标准 MCP Tools 完整中文文档（与 `mcp_server.mjs` TOOLS 列表保持 1:1 对齐）。 */
export const MCP_TOOLS_CATALOG: readonly McpToolDoc[] = [
  {
    name: "doubao_media_health",
    title: "全通道健康检查",
    category: "ops",
    categoryLabel: "诊断与运维",
    tone: "green",
    channelLabel: "网关 / 直连",
    costLabel: "零扣费 · 只读",
    readOnly: true,
    summary: "检查隔离豆包工位登录态、本地 HTTP 网关、方舟密钥池、本地 SFX 与声优预设数量。",
    details:
      "建议作为 Agent 执行媒体任务前的第一步。优先探测本地 HTTP 网关 /v1/health；若网关未启动，自动在进程内直连检测 CDP 端口与方舟配置并返回 via: \"direct\"。",
    params: [],
    exampleArgs: {},
    promptExample: "请先调用 doubao_media_health 检查豆包媒体网关、隔离工位登录状态和方舟密钥池是否就绪。",
    returns: [
      { field: "via", description: "执行通道：gateway（本地网关）或 direct（离线直连）" },
      { field: "imageReady", description: "隔离豆包工位是否已连接且完成登录，可直接免费生图" },
      { field: "providers.doubaoCdp", description: "CDP 端口、登录状态与页面状态详情" },
      { field: "providers.volcengineArk", description: "方舟密钥池健康数、调度策略与模型配置" },
      { field: "providers.localSfx", description: "本地零依赖 SFX 合成器与可用预设数（15）" },
    ],
  },
  {
    name: "doubao_generate_image",
    title: "Seedream 5.5 生图",
    category: "image",
    categoryLabel: "生图与会话",
    tone: "blue",
    channelLabel: "隔离工位 CDP",
    costLabel: "免费 · 无水印",
    summary: "通过隔离无头 Chrome 豆包工位生成 2K+ 无水印原图，支持原生 RGBA 透明底与多参考图垫图。",
    details:
      "纯后台静默运行，零弹窗且不干扰日常浏览器与个人豆包。传入 refs 时，小于 64px 的小图会自动放大至 >=128px 以防豆包 40x40 拒收；若豆包偶发丢图（“没有拿到图片”），默认自动重传重试一次（autoRecovered: true）。",
    params: [
      {
        name: "prompt",
        type: "string",
        required: true,
        description: "中英文生图提示词，建议写清主体、画风、构图、光影及准确文字。",
      },
      {
        name: "output_path",
        type: "string",
        defaultValue: "<dataDir>/mcp_out/img_*.png",
        description: "目标 PNG 路径，强烈建议传绝对路径，或与 workspace_root 搭配使用相对路径。",
      },
      {
        name: "workspace_root",
        type: "string",
        description: "可选绝对工作区目录，用于解析相对路径形式的 output_path 与 refs。",
      },
      {
        name: "ratio",
        type: "string",
        defaultValue: "按 size 推断或 1:1",
        enumValues: ["1:1", "3:4", "4:3", "9:16", "16:9", "2:3", "3:2"],
        description: "目标宽高比；若指定了 size 且省略 ratio 会自动推断。",
      },
      {
        name: "size",
        type: "string",
        description: "可选像素尺寸 WxH（如 256x320、512x512）。透明图等比居中留白，非透明图等比居中裁切。",
      },
      {
        name: "transparent",
        type: "boolean",
        defaultValue: "按 prompt 自动判断",
        description: "显式开关豆包原生透明背景（true 输出 RGBA 透明 PNG，false 保留背景）。",
      },
      {
        name: "background",
        type: "string",
        defaultValue: "auto",
        enumValues: ["transparent", "keep", "auto"],
        description: "背景模式，直接映射豆包生图界面透明开关。",
      },
      {
        name: "refs",
        type: "string[]",
        description: "本地参考图路径数组（支持绝对路径、相对 workspace_root 或 URL/data URI）。",
      },
      {
        name: "conversation_id",
        type: "string",
        description: "传入已有会话 ID 可直接在该会话内继续生图（自动强绑定路由回原账号），继承比例与透明设置。",
      },
      {
        name: "account_id",
        type: "string",
        description: "可选：为新对话指定隔离豆包账号 ID；省略则按账号池策略（默认 round-robin）自动轮询调度。",
      },
      {
        name: "same_chat",
        type: "boolean",
        defaultValue: "false",
        description: "是否复用上一条豆包会话；默认 false（开新会话防止历史图片串图）。",
      },
      {
        name: "auto_retry_ref_drop",
        type: "boolean",
        defaultValue: "true",
        description: "当携带参考图且豆包回复未收到图片时，自动在同一会话重传并重试一次。",
      },
      {
        name: "urhox_srgb",
        type: "boolean",
        defaultValue: "false",
        description: "是否在 PNG 同目录生成 UrhoX 3D 引擎配套的 sRGB .xml 贴图描述文件。",
      },
      {
        name: "timeout_ms",
        type: "number",
        defaultValue: "180000",
        description: "生图超时时间（毫秒）。",
      },
    ],
    exampleArgs: {
      prompt: "一只手绘 Q 版可颂柴犬潮玩盲盒公仔，柔和棚拍光，纯透明背景，居中完整全身",
      output_path: "/Users/you/project/assets/croissant_shiba.png",
      ratio: "3:4",
      size: "512x680",
      transparent: true,
    },
    promptExample:
      "用 doubao_generate_image 生成一张透明底的 Q 版可颂柴犬盲盒立绘，比例 3:4，保存到当前项目的 assets/croissant_shiba.png，并记住返回的 conversationId。",
    returns: [
      { field: "absFile", description: "最终落盘的绝对 PNG 文件路径" },
      { field: "width / height / hasAlpha", description: "输出图片宽高与是否包含真实 Alpha 透明通道" },
      { field: "conversationId", description: "豆包会话 ID，供后续多轮修图续接使用（已强绑定创建账号）" },
      { field: "accountId / accountLabel / cdpPort", description: "实际承接本次生成的隔离豆包账号 ID、备注与 CDP 端口" },
      { field: "assistantReply / followUp", description: "豆包文字回复与编号追问建议（options）" },
      { field: "autoRecovered / seconds", description: "是否触发过丢图自愈重试及总耗时（秒）" },
    ],
  },
  {
    name: "doubao_generate_video",
    title: "Seedance 视频生成",
    category: "video",
    categoryLabel: "视频生成",
    tone: "teal",
    channelLabel: "隔离工位 CDP",
    costLabel: "免费额度 · 无水印 MP4",
    summary: "调用豆包原生「视频生成」技能（Seedance 系列）生成 4–15 秒高清 MP4，支持图生视频与自动参数确认。",
    details:
      "自动切换至豆包「视频生成」技能，支持选择模型、画幅比例与 4–15s 时长滑块。免费账号默认支持 seedance-2.0-mini 与 seedance-2.0-fast；若请求带「升级」标记的模型会只读拦截返回 MODEL_UPGRADE_REQUIRED（多号池下可自动切往已升级账号）。默认 auto_confirm=true 自动回复豆包参数确认步，完成后优先提取无水印 MP4（removeAiWatermarkVideoUrl）直下并解析真实分辨率与时长。",
    params: [
      {
        name: "prompt",
        type: "string",
        description: "中英文视频提示词，建议描述主体、动作、镜头运动、光影风格及声音氛围（download_existing=true 时可省略，其余情况必填）。",
      },
      {
        name: "output_path",
        type: "string",
        defaultValue: "<dataDir>/mcp_out/vid_*.mp4",
        description: "目标 MP4 路径，强烈建议传绝对路径，或与 workspace_root 搭配使用相对路径。",
      },
      {
        name: "workspace_root",
        type: "string",
        description: "可选绝对工作区目录，用于解析相对路径形式的 output_path 与 refs。",
      },
      {
        name: "model",
        type: "string",
        defaultValue: "auto",
        enumValues: ["auto", "seedance-2.0-mini", "seedance-2.0-fast", "seedance-2.0", "seedance-2.5-flash", "seedance-2.5"],
        description: "Seedance 视频模型；免费账号可用 seedance-2.0-mini（日常）和 seedance-2.0-fast（快速）。",
      },
      {
        name: "ratio",
        type: "string",
        defaultValue: "auto",
        enumValues: ["auto", "3:4", "4:3", "9:16", "16:9", "1:1", "21:9"],
        description: "目标视频画幅比例。",
      },
      {
        name: "duration_seconds",
        type: "number",
        defaultValue: "按 UI 默认（通常 10s）",
        description: "目标视频时长（秒），支持 4–15 整数。",
      },
      {
        name: "refs",
        type: "string[]",
        description: "可选参考图 / 首尾帧图片路径数组（用于图生视频，小于 64px 自动等比放大防拒收）。",
      },
      {
        name: "auto_confirm",
        type: "boolean",
        defaultValue: "true",
        description: "豆包返回「视频生成参数确认」时是否自动回复确认并启动渲染；false 时停在确认步返回会话 ID。",
      },
      {
        name: "prefer_unwatermarked",
        type: "boolean",
        defaultValue: "true",
        description: "优先下载无 AI 水印的原片 MP4（removeAiWatermarkVideoUrl），不可用时自动降级。",
      },
      {
        name: "download_existing",
        type: "boolean",
        defaultValue: "false",
        description: "零扣费回捞模式：为 true 时仅需传入 conversation_id（无需 prompt），绝不发送新消息；直接下载该会话最新成品，若仍在云端渲染则安静等待推送后下载。",
      },
      {
        name: "same_chat",
        type: "boolean",
        defaultValue: "false",
        description: "是否复用上一条豆包会话；默认 false（开启干净新对话）。",
      },
      {
        name: "conversation_id",
        type: "string",
        description: "可选已有会话 ID，直接在该绑定账号的会话内继续生成视频并继承上次参数。",
      },
      {
        name: "account_id",
        type: "string",
        description: "可选：为新视频对话指定隔离豆包账号 ID；省略则按账号池策略自动轮询调度。",
      },
      {
        name: "auto_retry_ref_drop",
        type: "boolean",
        defaultValue: "true",
        description: "携带参考图且豆包回复未收到图片时，自动在同一会话重传并重试一次。",
      },
      {
        name: "timeout_ms",
        type: "number",
        defaultValue: "360000",
        description: "含云端异步渲染在内的总超时时间（毫秒，默认 6 分钟）。",
      },
    ],
    exampleArgs: {
      prompt: "一片金黄色秋叶在微风中缓慢飘落到平静水面上，激起轻柔涟漪，柔和自然光，电影质感",
      output_path: "/Users/you/project/assets/video/autumn_leaf.mp4",
      model: "seedance-2.0-mini",
      ratio: "16:9",
      duration_seconds: 5,
      auto_confirm: true,
    },
    promptExample:
      "用 doubao_generate_video（model: \"seedance-2.0-mini\", ratio: \"16:9\", duration_seconds: 5）生成一段秋叶飘落水面的电影感短视频，保存到当前项目的 assets/video/autumn_leaf.mp4。",
    returns: [
      { field: "absFile", description: "最终落盘的绝对 MP4 文件路径（auto_confirm=false 待确认时为空）" },
      { field: "width / height / durationSec / bytes", description: "MP4 容器解析出的真实分辨率、时长（秒）与文件字节数" },
      { field: "unwatermarked / model / modelLabel", description: "是否为无水印原片以及实际生效的 Seedance 模型" },
      { field: "coverUrl / videoId", description: "视频高清封面图链接与豆包 video_id" },
      { field: "conversationId / autoConfirmed", description: "强绑定所属账号的会话 ID 与是否执行了自动参数确认" },
      { field: "fetchedExisting / waitedForRender", description: "是否为 download_existing 零扣费回捞以及是否等待了后台渲染" },
      { field: "accountId / accountLabel / cdpPort / seconds", description: "承接本次生成的隔离账号信息与总耗时（秒）" },
    ],
  },
  {
    name: "doubao_continue_conversation",
    title: "多轮会话续接",
    category: "image",
    categoryLabel: "生图与会话",
    tone: "blue",
    channelLabel: "隔离工位 CDP",
    costLabel: "免费 · 上下文锁定",
    summary: "按 conversation_id 在已有豆包会话内继续修图、视频确认/续生成（expect_video=true）或纯文字追问。",
    details:
      "自动继承该会话上一轮的参数设置（除非本次显式覆盖）。既适合保持角色画风一致的多轮修图迭代，也适合视频参数确认与再次生成（expect_video: true），或在遇到 NEEDS_CLARIFICATION / REF_IMAGE_NOT_RECEIVED 后精准恢复。",
    params: [
      {
        name: "conversation_id",
        type: "string",
        required: true,
        description: "目标会话 ID（来自 doubao_generate_image / doubao_generate_video 或 doubao_list_conversations，自动路由回原绑定账号）。",
      },
      {
        name: "account_id",
        type: "string",
        description: "可选账号提示（仅用于未入账且离线侧栏找不到的历史会话；若账本已绑定则校验一致性，不一致报 ACCOUNT_MISMATCH）。",
      },
      {
        name: "prompt",
        type: "string",
        required: true,
        description: "续接指令、局部修改要求、视频参数确认语（如 \"确认开始生成\"）、编号回复（如 \"1\"）或纯文字追问。",
      },
      {
        name: "expect_image",
        type: "boolean",
        defaultValue: "true",
        description: "true 表示等待新图落盘；false 表示仅进行纯文字多轮问答（当 expect_video=true 时自动忽略）。",
      },
      {
        name: "expect_video",
        type: "boolean",
        defaultValue: "false",
        description: "true 表示在该会话内确认/继续 Seedance 视频生成并等待 MP4 落盘（优先于 expect_image）。",
      },
      {
        name: "output_path",
        type: "string",
        defaultValue: "<dataDir>/mcp_out/cont_*.png 或 cont_vid_*.mp4",
        description: "目标 PNG（图片）或 MP4（视频）输出路径。",
      },
      {
        name: "workspace_root",
        type: "string",
        description: "可选绝对工作区目录，用于解析相对路径。",
      },
      {
        name: "model",
        type: "string",
        defaultValue: "继承原会话 / auto",
        enumValues: ["auto", "seedance-2.0-mini", "seedance-2.0-fast", "seedance-2.0", "seedance-2.5-flash", "seedance-2.5"],
        description: "当 expect_video=true 时可选覆盖 Seedance 视频模型。",
      },
      {
        name: "ratio",
        type: "string",
        defaultValue: "继承原会话",
        enumValues: ["auto", "1:1", "3:4", "4:3", "9:16", "16:9", "2:3", "3:2", "21:9"],
        description: "可选宽高比覆盖。",
      },
      {
        name: "duration_seconds",
        type: "number",
        defaultValue: "继承原会话",
        description: "当 expect_video=true 时可选覆盖视频时长（4–15 秒）。",
      },
      {
        name: "auto_confirm",
        type: "boolean",
        defaultValue: "true",
        description: "当 expect_video=true 时，若豆包再次回复参数确认是否自动确认启动生成。",
      },
      {
        name: "size",
        type: "string",
        description: "可选输出像素尺寸 WxH（生图模式）。",
      },
      {
        name: "transparent",
        type: "boolean",
        defaultValue: "继承原会话",
        description: "可选透明背景开关覆盖（生图模式）。",
      },
      {
        name: "background",
        type: "string",
        defaultValue: "继承原会话",
        enumValues: ["transparent", "keep", "auto"],
        description: "可选背景模式覆盖（生图模式）。",
      },
      {
        name: "refs",
        type: "string[]",
        description: "可选：在本轮续接中补充或重新上传参考图路径。",
      },
      {
        name: "auto_retry_ref_drop",
        type: "boolean",
        defaultValue: "true",
        description: "参考图丢失时是否自动重传重试一次。",
      },
      {
        name: "urhox_srgb",
        type: "boolean",
        defaultValue: "false",
        description: "是否输出配套 UrhoX sRGB .xml 文件（生图模式）。",
      },
      {
        name: "timeout_ms",
        type: "number",
        defaultValue: "180000（视频 360000）",
        description: "超时时间（毫秒）。",
      },
    ],
    exampleArgs: {
      conversation_id: "conv_example_123456",
      prompt: "保持角色造型和透明背景不变，把配色改为冰蓝星光限定款，加上微弱星屑高光",
      output_path: "/Users/you/project/assets/croissant_shiba_ice.png",
    },
    promptExample:
      "基于刚才的 conversationId，调用 doubao_continue_conversation 把配色改成冰蓝星光款，保持透明底，另存为 assets/croissant_shiba_ice.png。",
    returns: [
      { field: "kind", description: "结果类型：image、video 或 text" },
      { field: "absFile", description: "新图 PNG 或视频 MP4 绝对路径" },
      { field: "assistantReply / followUp", description: "本轮助手文字回复与后续建议" },
      { field: "accountId / accountLabel / cdpPort", description: "命中的绑定豆包账号信息" },
      { field: "turnCount / canContinue", description: "累计轮次与是否可继续续接" },
    ],
  },
  {
    name: "doubao_list_conversations",
    title: "会话账本与历史读取",
    category: "image",
    categoryLabel: "生图与会话",
    tone: "teal",
    channelLabel: "本地账本 + 侧栏",
    costLabel: "零扣费 · 只读",
    readOnly: true,
    summary: "列出近期豆包会话（合并本地产物账本与实时侧栏），或按 conversation_id 读取历史消息轮次。",
    details:
      "不传 conversation_id 时返回最近会话列表（含上次输出文件、提示词、比例、透明标记）；传入 conversation_id 时读取该会话最近 N 轮 user/assistant 对话，便于跨会话恢复上下文。",
    params: [
      {
        name: "conversation_id",
        type: "string",
        description: "可选：传入具体会话 ID 即可读取其近期对话轮次，而非列出全部会话。",
      },
      {
        name: "account_id",
        type: "string",
        description: "可选：列表模式下按绑定豆包账号 ID 筛选；详情模式下作为未入账会话的归属提示。",
      },
      {
        name: "limit",
        type: "number",
        defaultValue: "20",
        description: "列表模式下最多返回的会话条数（上限 60）。",
      },
      {
        name: "last_turns",
        type: "number",
        defaultValue: "6",
        description: "详情模式下读取的最近消息轮次数量。",
      },
      {
        name: "include_live_sidebar",
        type: "boolean",
        defaultValue: "true",
        description: "是否合并隔离豆包实时侧栏中的最新会话。",
      },
    ],
    exampleArgs: {
      limit: 10,
      include_live_sidebar: true,
    },
    promptExample: "调用 doubao_list_conversations 查看最近 10 条生图会话，帮我找到之前做盲盒立绘的 conversationId。",
    returns: [
      { field: "conversations", description: "列表模式：包含 conversationId、title、lastOutFile、lastPrompt、ratio、transparent" },
      { field: "messages / ledger", description: "详情模式：按时间顺序的 user/assistant 文本与图片数，及本地账本记录" },
    ],
  },
  {
    name: "doubao_generate_bgm",
    title: "背景音乐 BGM 生成",
    category: "audio",
    categoryLabel: "音频与音效",
    tone: "purple",
    channelLabel: "方舟 Seed-Audio-1.5",
    costLabel: "方舟密钥池",
    summary: "调用火山方舟生成纯器乐或人声 BGM，支持无缝循环交叉淡化与 LUFS 响度标准化。",
    details:
      "自动经过方舟多密钥池智能调度，遇到 429 限流或 402 余额不足自动熔断切换下一把健康密钥。本机安装 FFmpeg 时自动完成 44.1kHz 立体声 LUFS 标准化与尾首三角交叉淡化无缝循环。",
    params: [
      {
        name: "prompt",
        type: "string",
        required: true,
        description: "曲风、乐器编配、速度 BPM、情绪与场景氛围描述。",
      },
      {
        name: "output_path",
        type: "string",
        defaultValue: "<dataDir>/mcp_out/bgm_*.ogg",
        description: "目标音频路径（.ogg / .wav / .mp3），优先传绝对路径。",
      },
      {
        name: "workspace_root",
        type: "string",
        description: "可选绝对工作区目录，用于解析相对 output_path。",
      },
      {
        name: "duration_seconds",
        type: "number",
        defaultValue: "60",
        description: "目标音乐时长（秒）。",
      },
      {
        name: "loop_crossfade",
        type: "number",
        defaultValue: "2.0",
        description: "无缝循环尾首交叉淡化时长（秒），设为 0 关闭循环处理。",
      },
      {
        name: "lufs",
        type: "number",
        defaultValue: "-16",
        description: "目标综合响度（LUFS），BGM 默认 -16。",
      },
      {
        name: "instrumental",
        type: "boolean",
        defaultValue: "true",
        description: "是否生成纯器乐无演唱人声。",
      },
      {
        name: "output_format",
        type: "string",
        defaultValue: "按后缀推断或 ogg",
        enumValues: ["ogg", "wav", "mp3"],
        description: "输出音频封装格式。",
      },
    ],
    exampleArgs: {
      prompt: "法式温馨手帐咖啡馆圆舞曲，钢琴与八音盒主奏，轻柔木吉他拨弦，96 BPM，治愈放松",
      output_path: "/Users/you/project/assets/audio/bgm_cafe_waltz.ogg",
      duration_seconds: 45,
      loop_crossfade: 2.0,
      lufs: -16,
      instrumental: true,
    },
    promptExample:
      "用 doubao_generate_bgm 生成一段 45 秒可无缝循环的温馨八音盒钢琴纯音乐 BGM，保存到 assets/audio/bgm_cafe.ogg。",
    returns: [
      { field: "absFile", description: "最终音频文件绝对路径" },
      { field: "durationSec", description: "实际音频时长（秒）" },
      { field: "usedKeyLabel / failoverCount", description: "命中的方舟密钥标签与故障转移次数" },
    ],
  },
  {
    name: "doubao_generate_sfx",
    title: "拟真 / 本地 SFX 音效",
    category: "audio",
    categoryLabel: "音频与音效",
    tone: "amber",
    channelLabel: "方舟 / 本地物理建模",
    costLabel: "可选零成本离线",
    summary: "支持方舟拟真 Foley/ASMR 音效，以及纯 Node.js 15 套零延迟物理建模本地 UI/盲盒音效。",
    details:
      "provider 为 auto 时：仅传 preset 自动走 local-sfx（无需联网、无需密钥、毫秒级输出 44.1kHz 立体声）；传入 prompt 则走方舟 Seed-Audio-1.5 拟真音效。也可显式指定 provider: \"local-sfx\" 配合中文描述自动匹配配方。",
    params: [
      {
        name: "prompt",
        type: "string",
        description: "音效文字描述（prompt 与 preset 至少提供一个）。",
      },
      {
        name: "preset",
        type: "string",
        description: "本地音效预设 ID，如 ui_click、ui_hover、box_open_pop、coin_get、rarity_secret 等（共 15 套）。",
      },
      {
        name: "provider",
        type: "string",
        defaultValue: "auto",
        enumValues: ["auto", "ark", "local-sfx"],
        description: "合成引擎选择：auto / ark（方舟拟真）/ local-sfx（本地离线零依赖）。",
      },
      {
        name: "output_path",
        type: "string",
        defaultValue: "<dataDir>/mcp_out/sfx_*.ogg",
        description: "目标音频路径（.ogg / .wav / .mp3）。",
      },
      {
        name: "workspace_root",
        type: "string",
        description: "可选绝对工作区目录。",
      },
      {
        name: "duration_seconds",
        type: "number",
        description: "目标时长（秒），主要用于方舟拟真音效（如 1.5 ~ 4）。",
      },
      {
        name: "lufs",
        type: "number",
        defaultValue: "-14",
        description: "目标综合响度（LUFS），SFX 默认 -14。",
      },
      {
        name: "pitch",
        type: "number",
        defaultValue: "1.0",
        description: "仅 local-sfx：音高倍率（>1 更清脆尖亮，<1 更低沉）。",
      },
      {
        name: "seed",
        type: "number",
        defaultValue: "42",
        description: "仅 local-sfx：随机种子，用于保证合成结果可复现。",
      },
      {
        name: "output_format",
        type: "string",
        defaultValue: "按后缀推断或 ogg",
        enumValues: ["ogg", "wav", "mp3"],
        description: "输出音频封装格式。",
      },
    ],
    exampleArgs: {
      provider: "local-sfx",
      preset: "rarity_secret",
      pitch: 1.05,
      seed: 42,
      output_format: "wav",
      output_path: "/Users/you/project/assets/audio/sfx_ssr.wav",
    },
    promptExample:
      "用 doubao_generate_sfx 的 local-sfx 模式生成开盒（box_open_pop）和隐藏款出货（rarity_secret）两个 WAV 音效放到 assets/audio/。",
    returns: [
      { field: "absFile", description: "音频产物绝对路径" },
      { field: "provider / model", description: "实际使用的引擎（local-sfx 或 ark）与模型名" },
      { field: "durationSec / meta", description: "时长、采样率与声道元数据" },
    ],
  },
  {
    name: "doubao_generate_voice",
    title: "角色配音 TTS 合成",
    category: "voice",
    categoryLabel: "角色配音",
    tone: "rose",
    channelLabel: "TTS 2/3 · 方舟 speaker://",
    costLabel: "凭据优先 / 方舟回退",
    summary: "使用 14 套内置官方中文角色声优预设（或原始 speakerId）合成带情感表演的角色台词。",
    details:
      "provider 为 auto 时，若已在「方舟密钥池」页面配置语音控制台凭据（DOUBAO_VOICE_API_KEY 或 AppID + AccessKey），优先走 TTS 2.0/3.0 额度；否则自动回退方舟 Seed-Audio-1.5 speaker:// 通道。",
    params: [
      {
        name: "text",
        type: "string",
        required: true,
        description: "需要合成的角色台词文本。",
      },
      {
        name: "voice",
        type: "string",
        defaultValue: "fan_caomei",
        description: "角色预设 ID（先调 doubao_list_voices 查看全部 14 套，如 atelier_host、star_narrator）或原始 speakerId。",
      },
      {
        name: "emotion",
        type: "string",
        description: "可选情感表演指令，如“甜美温柔、带着笑意欢喜”。",
      },
      {
        name: "output_path",
        type: "string",
        defaultValue: "<dataDir>/mcp_out/vo_*.ogg",
        description: "目标音频路径（.ogg / .wav / .mp3）。",
      },
      {
        name: "workspace_root",
        type: "string",
        description: "可选绝对工作区目录。",
      },
      {
        name: "provider",
        type: "string",
        defaultValue: "auto",
        enumValues: ["auto", "ark", "tts2", "tts3"],
        description: "语音合成通道；tts3 需要配置 DOUBAO_VOICE_API_KEY。",
      },
      {
        name: "speed",
        type: "number",
        defaultValue: "1.0",
        description: "语速倍率。",
      },
      {
        name: "pitch",
        type: "number",
        defaultValue: "0",
        description: "音调偏移值。",
      },
      {
        name: "lufs",
        type: "number",
        defaultValue: "-14",
        description: "目标综合响度（LUFS）。",
      },
      {
        name: "output_format",
        type: "string",
        defaultValue: "按后缀推断或 ogg",
        enumValues: ["ogg", "wav", "mp3"],
        description: "输出音频封装格式。",
      },
    ],
    exampleArgs: {
      text: "欢迎来到随心百宝！今天想先打开哪一个盲盒呢？",
      voice: "atelier_host",
      emotion: "温暖甜美、元气欢迎",
      speed: 1.0,
      output_format: "wav",
      output_path: "/Users/you/project/assets/audio/vo_welcome.wav",
    },
    promptExample:
      "先查 doubao_list_voices 挑一个温暖元气的店主女声，再调用 doubao_generate_voice 合成欢迎台词并保存到 assets/audio/vo_welcome.wav。",
    returns: [
      { field: "absFile", description: "语音文件绝对路径" },
      { field: "voice / speakerId", description: "实际命中的预设与底层官方音色 ID" },
      { field: "durationSec / usedKeyLabel", description: "时长与命中的密钥标签（走方舟通道时）" },
    ],
  },
  {
    name: "doubao_list_voices",
    title: "查询角色声优预设",
    category: "voice",
    categoryLabel: "角色配音",
    tone: "rose",
    channelLabel: "本地内置词典",
    costLabel: "零扣费 · 只读",
    readOnly: true,
    summary: "返回全部 14 套内置豆包官方中文角色声优预设的 ID、角色名、speakerId 与默认情感。",
    details:
      "所有 speakerId 均来自官方 *_uranus_bigtts 精品音色，同时兼容方舟 speaker:// 与豆包 TTS 2.0/3.0。可在「会话与预设 → 角色音色」里直观浏览全部名片。",
    params: [],
    exampleArgs: {},
    promptExample: "调用 doubao_list_voices 列出所有内置角色声优预设，推荐适合旁白和少年角色的 ID。",
    returns: [
      { field: "count", description: "可用预设总数（14）" },
      { field: "voices[]", description: "每项包含 id、name、speakerId、defaultEmotion" },
    ],
  },
  {
    name: "doubao_ark_key_pool",
    title: "方舟密钥池调度管理",
    category: "ops",
    categoryLabel: "诊断与运维",
    tone: "teal",
    channelLabel: "本地密钥池",
    costLabel: "零扣费 · 始终脱敏",
    summary: "查看方舟多密钥池状态、切换调度策略、重置熔断冷却或执行零扣费 GET /models 测活。",
    details:
      "任何操作均只返回脱敏后的密钥掩码（不会向模型暴露明文 API Key）。所有策略变更与冷却重置即时热生效。",
    params: [
      {
        name: "action",
        type: "string",
        defaultValue: "list",
        enumValues: ["list", "strategy", "reset", "test", "quota"],
        description: "list 查看状态；strategy 切换策略；reset 清除冷却；test 零扣费测活；quota 查询余额与各模型额度并自动恢复有额度密钥（不启手动关闭项）。",
      },
      {
        name: "strategy",
        type: "string",
        enumValues: ["random", "round-robin", "least-used"],
        description: "当 action=\"strategy\" 时的目标调度策略。",
      },
      {
        name: "id",
        type: "string",
        description: "可选：仅针对单把密钥执行 reset / test；省略则作用于全部已启用密钥。",
      },
    ],
    exampleArgs: {
      action: "test",
    },
    promptExample: "调用 doubao_ark_key_pool 对当前方舟密钥池做一次零扣费测活，并汇报健康密钥数量。",
    returns: [
      { field: "strategy / summary", description: "当前调度策略及 total / healthy / coolingDown / invalid 统计" },
      { field: "keys[]", description: "脱敏密钥列表、状态、冷却剩余秒数与成功/失败计数" },
    ],
  },
  {
    name: "doubao_account_pool",
    title: "豆包多账号池管理",
    category: "ops",
    categoryLabel: "诊断与运维",
    tone: "blue",
    channelLabel: "多工位隔离池",
    costLabel: "零扣费 · 会话强绑定",
    summary: "查看全部隔离豆包账号工位的实时状态、切换轮询调度策略，或在手动完成人机验证后重置待验证/冷却状态。",
    details:
      "支持 round-robin（默认顺序轮询）、least-used（最少使用）与 random（随机）三种新对话分配策略。已有会话始终强绑定回原创建账号；若某账号触发人机验证（needs_verify），不会自动跳过绕过，需用户在随心百宝前台手动完成后再恢复。",
    params: [
      {
        name: "action",
        type: "string",
        defaultValue: "list",
        enumValues: ["list", "strategy", "reset", "refresh"],
        description: "list 查看账号池实时状态；strategy 切换轮询策略；reset 清除冷却或待验证标记；refresh 主动探活并恢复已到期/跨天额度账号（不启手动关闭项）。",
      },
      {
        name: "strategy",
        type: "string",
        enumValues: ["round-robin", "least-used", "random"],
        description: "当 action=\"strategy\" 时的目标调度策略（默认 round-robin）。",
      },
      {
        name: "id",
        type: "string",
        description: "可选：仅针对单个账号 ID 执行 reset；省略则重置全部账号状态。",
      },
    ],
    exampleArgs: {
      action: "list",
    },
    promptExample: "调用 doubao_account_pool 查看所有豆包隔离账号的在线、登录、绑定会话与待验证状态。",
    returns: [
      { field: "strategy / summary", description: "当前轮询策略及 total / enabled / healthy / needsVerify / coolingDown 统计" },
      { field: "accounts[]", description: "各账号的 id、label、cdpPort、status、sessionCount、successCount 与 lastError" },
    ],
  },
  {
    name: "doubao_service_control",
    title: "静默服务启停控制",
    category: "ops",
    categoryLabel: "诊断与运维",
    tone: "green",
    channelLabel: "本地编排器",
    costLabel: "零弹窗 · 隔离运行",
    summary: "查看运行状态或纯后台静默启动/重启隔离豆包工位与本地 HTTP 网关，不触碰个人豆包。",
    details:
      "当 doubao_media_health 显示工位或网关未启动时，Agent 可直接执行 action: \"start-all\" 自动拉起全部已启用账号。若工位尚未登录豆包账号，仍需回到随心百宝界面点击一次「扫码登录豆包」。",
    params: [
      {
        name: "action",
        type: "string",
        required: true,
        enumValues: ["status", "start-all", "start-doubao", "restart-doubao", "restart-gateway"],
        description: "status 查状态；start-all 启动全部；start-doubao 仅启工位；restart-doubao / restart-gateway 单独重启。",
      },
      {
        name: "account_id",
        type: "string",
        description: "可选：仅启停或查看单个隔离豆包账号工位；省略则作用于全部已启用账号。",
      },
    ],
    exampleArgs: {
      action: "start-all",
    },
    promptExample: "如果豆包媒体网关尚未运行，请调用 doubao_service_control（action: start-all）在后台静默启动。",
    returns: [
      { field: "ok / action", description: "执行是否成功及实际动作名称" },
      { field: "worker / gateway", description: "隔离工位 CDP 与本地 HTTP 网关最新状态" },
    ],
  },
];

/** 6 大高频实战工作流教程。 */
export const MCP_TUTORIALS: readonly McpTutorialStep[] = [
  {
    id: "health-and-boot",
    badge: "入门 · 1",
    tone: "green",
    title: "首次连通性验证与后台静默拉起",
    scenario: "刚完成客户端一键接入，确认 AI 已经能发现并调用豆包 MCP，且各通道均在线。",
    flow: ["doubao_media_health", "判断 imageReady", "doubao_service_control(start-all)"],
    promptTemplate:
      "请调用 doubao_media_health 检查豆包媒体网关状态。如果网关或隔离工位未启动，请调用 doubao_service_control（action: \"start-all\"）在后台静默启动并再次回报各通道是否可用。",
    toolName: "doubao_media_health",
    toolArgs: {},
    tips: [
      "若 imageReady 为 false 且提示未登录，请在顶部点击「扫码登录豆包」完成一次登录，之后会自动切回无头静默模式。",
      "本地 HTTP 网关即使未运行，MCP 也会自动降级为进程内直连（via: \"direct\"），不会直接报错中断。",
    ],
  },
  {
    id: "transparent-image",
    badge: "生图 · 2",
    tone: "blue",
    title: "免费无水印透明底素材生产（Seedream 5.5）",
    scenario: "制作游戏精灵、UI 图标、潮玩立绘、App Logo 等需要真实 Alpha 透明背景的 PNG 素材。",
    flow: ["doubao_generate_image", "transparent: true", "绝对路径落盘 PNG"],
    promptTemplate:
      "请调用 doubao_generate_image 为我生成一张透明底 PNG 图标：主题是「微缩玻璃星球手办，柔和暖光，居中完整无裁切」，ratio 设为 \"1:1\"，size 设为 \"512x512\"，显式传 transparent: true，保存到当前工作区的 assets/icons/planet.png，并返回 hasAlpha 与 conversationId。",
    toolName: "doubao_generate_image",
    toolArgs: {
      prompt: "微缩玻璃星球手办，清透精致材质，柔和暖光，纯透明背景，居中完整无裁切",
      output_path: "/Users/you/project/assets/icons/planet.png",
      ratio: "1:1",
      size: "512x512",
      transparent: true,
    },
    tips: [
      "始终传绝对 output_path（或 workspace_root + 相对路径），避免文件落到默认 mcp_out 目录找不到。",
      "指定 size 时，透明图会自动等比缩放居中留白（不裁切主体），非透明图会自动等比居中裁切（不变形）。",
    ],
  },
  {
    id: "ref-and-multiturn",
    badge: "进阶 · 3",
    tone: "teal",
    title: "参考图垫图 & 多轮连续修图（画风锁定）",
    scenario: "基于已有草图/图标做风格迁移，或对刚生成的角色换色、改配件、做同系列多款变体。",
    flow: ["doubao_generate_image(refs)", "保存 conversationId", "doubao_continue_conversation"],
    promptTemplate:
      "先参考当前项目的 assets/base_toy.png 调用 doubao_generate_image 生成「草莓奶霜配色盲盒」；完成后记住 conversationId，再调用 doubao_continue_conversation 保持造型、比例与透明背景不变，追加生成一版「薄荷巧克力配色」保存到 assets/toy_mint.png。",
    toolName: "doubao_continue_conversation",
    toolArgs: {
      conversation_id: "conv_replace_with_real_id",
      prompt: "保持角色姿势、轮廓和透明背景不变，把整体配色改为薄荷巧克力限定款",
      output_path: "/Users/you/project/assets/toy_mint.png",
    },
    tips: [
      "小于 64px 的小参考图会自动放大到 >=128px，避免触发豆包 40x40 上传拒收。",
      "若偶发参考图丢失，auto_retry_ref_drop 默认开启，会自动在同一会话重传并重试一次。",
      "若忘记录会话 ID，可先调 doubao_list_conversations 搜索历史账本，再传入 conversation_id 续接。",
    ],
  },
  {
    id: "bgm-and-sfx",
    badge: "音频 · 4",
    tone: "purple",
    title: "无缝循环 BGM 与零延迟 UI 音效批量产出",
    scenario: "为小游戏、交互原型或短视频快速配齐循环背景音乐与按钮/开盒/奖励反馈音效。",
    flow: ["doubao_generate_bgm(ark)", "doubao_generate_sfx(local-sfx)", "自动响度标准化"],
    promptTemplate:
      "请为我的盲盒页面生成 3 个音频资源：\n1) 用 doubao_generate_bgm 生成 45 秒纯器乐温馨咖啡馆 BGM（loop_crossfade: 2，lufs: -16）存到 assets/audio/bgm_lobby.ogg；\n2) 用 doubao_generate_sfx（provider: \"local-sfx\"）生成 ui_click 和 box_open_pop 两个 WAV 音效存到 assets/audio/。",
    toolName: "doubao_generate_bgm",
    toolArgs: {
      prompt: "温馨治愈系手帐小店背景音乐，木琴、原声吉他与轻柔电钢琴，92 BPM，无鼓点喧闹",
      output_path: "/Users/you/project/assets/audio/bgm_lobby.ogg",
      duration_seconds: 45,
      loop_crossfade: 2.0,
      lufs: -16,
      instrumental: true,
    },
    tips: [
      "UI 点击、悬停、金币、开盒等短音效优先选 provider: \"local-sfx\"，完全离线且零密钥消耗。",
      "拟真环境声 / Foley / ASMR 音效（如雨声、纸张翻页、玻璃碰撞）使用 provider: \"ark\" 效果最佳。",
    ],
  },
  {
    id: "voice-tts",
    badge: "配音 · 5",
    tone: "rose",
    title: "14 套官方角色声优配音与情感表演",
    scenario: "为 NPC、新手引导、看板娘或绘本旁白批量合成统一音色且富有情绪的中文台词。",
    flow: ["doubao_list_voices", "挑选 preset ID", "doubao_generate_voice(emotion)"],
    promptTemplate:
      "先调用 doubao_list_voices 查看内置角色音色；然后用 atelier_host（emotion: \"温暖甜美、元气欢迎\"）合成「欢迎光临奇盒工坊！」，再用 star_narrator（emotion: \"空灵梦幻、温柔庄重\"）合成「恭喜点亮隐藏款星海圣光！」，分别导出 WAV 到 assets/audio/。",
    toolName: "doubao_generate_voice",
    toolArgs: {
      text: "欢迎光临奇盒工坊！今天想先拆哪一只盲盒呀？",
      voice: "atelier_host",
      emotion: "温暖甜美、元气欢迎",
      output_format: "wav",
      output_path: "/Users/you/project/assets/audio/vo_host_hi.wav",
    },
    tips: [
      "在「方舟密钥池」页面配置语音控制台凭据后，provider: \"auto\" 会优先消耗 TTS 2.0/3.0 额度，未配置时自动回退方舟 speaker://。",
      "想指定 TTS 3.0 精品音色时，请配置 DOUBAO_VOICE_API_KEY 并传 provider: \"tts3\"。",
    ],
  },
  {
    id: "keypool-ops",
    badge: "运维 · 6",
    tone: "amber",
    title: "方舟密钥池零扣费巡检与多 Key 故障转移",
    scenario: "批量生产音频前先确认密钥池健康度，或切换轮询/最少调用策略、重置已恢复额度的密钥冷却。",
    flow: ["doubao_ark_key_pool(test)", "检查 healthy 数量", "strategy / reset"],
    promptTemplate:
      "在批量生成音频前，请调用 doubao_ark_key_pool 执行 action: \"test\" 做一次零扣费测活；如果有多把健康密钥，把调度策略切换为 \"least-used\"，然后把各密钥健康统计告诉我。",
    toolName: "doubao_ark_key_pool",
    toolArgs: {
      action: "strategy",
      strategy: "least-used",
    },
    tips: [
      "测活调用只发送零扣费 GET /models 探测请求，且返回值始终对 API Key 做掩码脱敏。",
      "自动熔断规则：402 冷却 6h · 401/403 冷却 24h · 404 冷却 1h · 429 冷却 60~180s · 5xx 冷却 20s。",
    ],
  },
  {
    id: "video-gen",
    badge: "视频 · 7",
    tone: "teal",
    title: "Seedance 原生视频生成（文生视频 / 图生视频）",
    scenario: "为游戏技能动画参考、过场短片、角色待机/巡逻动态或宣传素材一键生成 4–15 秒无水印 MP4。",
    flow: ["doubao_generate_video", "自动确认参数", "等待异步渲染", "直下无水印 MP4"],
    promptTemplate:
      "请调用 doubao_generate_video，使用 seedance-2.0-fast、16:9、duration_seconds: 5，基于参考图 refs: [\"assets/image/hero_idle.png\"] 生成一段角色披风随风飘动、手持武器微光蓄力的循环氛围短片，保存到 assets/video/hero_preview.mp4。",
    toolName: "doubao_generate_video",
    toolArgs: {
      prompt: "角色站在暗金古刹石阶上，披风在微风中缓慢飘动，金箍棒泛起柔和金色流光，固定机位，电影质感",
      output_path: "/Users/you/project/assets/video/hero_preview.mp4",
      model: "seedance-2.0-fast",
      ratio: "16:9",
      duration_seconds: 5,
      auto_confirm: true,
      prefer_unwatermarked: true,
    },
    tips: [
      "免费体验账号可用 seedance-2.0-mini（日常）和 seedance-2.0-fast（快速）；若请求需升级模型会安全返回 MODEL_UPGRADE_REQUIRED，不冷却账号。",
      "豆包生成视频默认先回参数确认，auto_confirm=true 会自动确认并持续等待 1–4 分钟异步渲染推送。",
      "若超时提示仍在云端渲染（stillRendering=true），直接传入 conversation_id 与 download_existing: true 即可零扣费回捞成品，绝不重复扣额。",
    ],
  },
];

/** OpenAI 兼容本地 HTTP 网关核心路由速查（与 `media_api_server.mjs` 一致）。 */
export const HTTP_ROUTES_DOC: readonly HttpRouteDoc[] = [
  { method: "GET", path: "/", summary: "内置网页状态面板", note: "浏览器直接打开查看实时健康 JSON" },
  { method: "GET", path: "/v1/health", summary: "全通道健康状态", note: "别名 /health，返回工位、方舟池、队列与计数" },
  { method: "GET", path: "/v1/models", summary: "OpenAI 兼容模型清单", note: "列出 Seedream / Seedance / Seed-Audio / TTS / local-sfx" },
  { method: "GET", path: "/v1/audio/voices", summary: "角色声优预设清单", note: "14 套官方 *_uranus_bigtts 预设" },
  { method: "GET", path: "/v1/sfx/presets", summary: "本地 SFX 预设清单", note: "15 套离线物理建模拟音配方" },
  { method: "POST", path: "/v1/images/generations", summary: "Seedream 5.5 生图", note: "串行排队，支持 transparent / ratio / size / refs" },
  { method: "POST", path: "/v1/videos/generations", summary: "Seedance 视频生成", note: "支持 model / ratio / duration_seconds(4-15) / refs / auto_confirm / download_existing，无水印 MP4 直下" },
  { method: "POST", path: "/v1/videos/fetch", summary: "视频零扣费回捞", note: "仅传 conversation_id 拉取已渲染成品（渲染中则安静等待），绝不发送新消息扣额" },
  { method: "POST", path: "/v1/doubao/continue", summary: "多轮会话续接", note: "按 conversation_id 续接修图、视频确认/续生成(expect_video)或纯文字追问" },
  { method: "GET", path: "/v1/doubao/conversations", summary: "近期会话列表", note: "支持 ?limit=30&live=1&account_id=... 合并多账号实时侧栏" },
  { method: "GET", path: "/v1/doubao/conversation", summary: "读取单会话历史", note: "参数 ?id=<conversationId>&turns=8（自动路由原绑定账号）" },
  { method: "GET", path: "/v1/doubao/accounts", summary: "多账号池状态与管理", note: "配套 POST /v1/doubao/accounts 及 /update /delete /strategy /reset" },
  { method: "POST", path: "/v1/audio/generations", summary: "BGM / SFX 音频生成", note: "别名 /v1/audio/music、/v1/audio/sfx" },
  { method: "POST", path: "/v1/audio/speech", summary: "角色语音合成 TTS", note: "优先 TTS 2.0/3.0，回退方舟 speaker://" },
];

/** 真实环境变量说明（与 `env_loader.mjs` / `mcp_server.mjs` / `ark_media.mjs` 一致）。 */
export const ENV_VARS_DOC: readonly EnvVarDoc[] = [
  {
    name: "DOUBAO_MEDIA_DATA_DIR",
    defaultValue: "~/Library/Application Support/app.wishbox.desktop/doubao-media",
    description: "核心配置项。MCP 自动读取该目录下的 .env.local（按修改时间热重载）、密钥池与会话账本。",
  },
  {
    name: "MEDIA_API_PORT",
    defaultValue: "27613",
    description: "本地 HTTP 网关端口（通常由随心百宝自动写入 .env.local，无需在 MCP 中重复配置）。",
  },
  {
    name: "DOUBAO_CDP_PORT",
    defaultValue: "9226",
    description: "隔离无头浏览器工位 CDP 调试端口（绝不触碰日常 Chrome 与个人豆包）。",
  },
  {
    name: "DOUBAO_PROFILE_DIR",
    defaultValue: "<dataDir>/chrome-profile",
    description: "隔离浏览器独立用户数据目录，用于保存豆包登录态 Cookie。",
  },
  {
    name: "DEFAULT_PROJECT_ROOT",
    defaultValue: "空",
    description: "可选默认项目根目录，HTTP 网关解析相对 assets/ 路径时的兜底目录。",
  },
  {
    name: "ARK_BASE_URL / ARK_AUDIO_MODEL",
    defaultValue: "doubao-seed-audio-1-5-261128",
    description: "火山方舟 API 基址与音频模型名，可在「方舟密钥池」页面可视化配置。",
  },
  {
    name: "DOUBAO_VOICE_API_KEY",
    defaultValue: "空",
    description: "可选豆包语音控制台 X-Api-Key（或使用 OPENSPEECH_APP_ID + OPENSPEECH_ACCESS_KEY）。",
  },
];

/** 豆包生图结构化错误码（与 `lib/bridge.mjs` `classifyDoubaoReplyError` 一致）。 */
export const ERROR_CODES_DOC: readonly ErrorCodeDoc[] = [
  {
    code: "REF_IMAGE_NOT_RECEIVED",
    retryable: true,
    meaning: "豆包回复未拿到上传的参考图。",
    action: "默认 auto_retry_ref_drop=true 会自动重传重试一次；若仍失败，用 conversation_id + refs 续接重试。",
  },
  {
    code: "QUOTA_EXHAUSTED",
    retryable: false,
    meaning: "当前豆包账号生图额度已达上限。",
    action: "在「服务概览」点击「签到」领取额度，或点「登录 / 切号」切换其他豆包账号。",
  },
  {
    code: "POLICY_REFUSED",
    retryable: false,
    meaning: "提示词触发豆包内容安全或版权限制。",
    action: "改写 prompt，避开受限品牌/真人/敏感词后重试。",
  },
  {
    code: "NEEDS_CLARIFICATION",
    retryable: false,
    meaning: "豆包未直接出图，而是反问确认需求细节。",
    action: "阅读返回的 assistantReply，调用 doubao_continue_conversation 传入 conversation_id 明确答复。",
  },
  {
    code: "TEXT_ONLY_REPLY",
    retryable: false,
    meaning: "豆包仅返回文字说明而未生成图片。",
    action: "续接同一会话并明确要求“直接生成图片”，或调整提示词。",
  },
  {
    code: "GENERATION_FAILED",
    retryable: true,
    meaning: "豆包服务端临时生成失败。",
    action: "等待片刻后在同会话或新会话直接重试。",
  },
  {
    code: "VERIFICATION_REQUIRED",
    retryable: false,
    meaning: "当前豆包账号触发人机验证 / 安全验证弹窗（系统不会自动破解或跨号绕过）。",
    action: "按返回的 accountLabel / cdpPort 在随心百宝「账号池」打开对应前台窗口手动完成验证，再切回后台或点恢复可用。",
  },
  {
    code: "RATE_LIMITED",
    retryable: true,
    meaning: "当前豆包账号请求过于频繁，触发临时限流冷却。",
    action: "新对话在多账号池下会自动轮询切换到其他健康账号；绑定会话请稍候再续接。",
  },
  {
    code: "ACCOUNT_MISMATCH",
    retryable: false,
    meaning: "传入的 account_id 与该 conversation_id 已绑定的所属账号不一致。",
    action: "去掉 account_id 参数让网关自动路由回原绑定账号，或改传正确的绑定账号 ID。",
  },
  {
    code: "BOUND_ACCOUNT_OFFLINE / DISABLED",
    retryable: false,
    meaning: "该会话强绑定的豆包账号当前离线、已停用或已被删除（BOUND_ACCOUNT_NOT_FOUND）。",
    action: "在「账号池」重新启用并启动对应账号工位后再续接（不会跨号串话）。",
  },
  {
    code: "MODEL_UPGRADE_REQUIRED",
    retryable: false,
    meaning: "所选 Seedance 视频模型（如 2.5 / 2.5 Flash / 2.0）在当前账号带有「升级」会员限制。",
    action: "改用免费可用的 seedance-2.0-mini 或 seedance-2.0-fast，或在账号池中启用已开通会员的豆包账号（不会冷却账号）。",
  },
  {
    code: "NEEDS_CONFIRMATION",
    retryable: false,
    meaning: "豆包返回了「视频生成参数确认」清单，等待确认后开始云端渲染。",
    action: "默认 auto_confirm=true 会自动确认；若显式设了 false，调用 doubao_continue_conversation（expect_video=true）回复确认即可。",
  },
  {
    code: "TOAST_ERROR / TIMEOUT",
    retryable: true,
    meaning: "页面提示异常或超过 timeout_ms（生图默认 180s / 视频默认 360s）未返回产物。",
    action: "检查网络与工位状态；若视频仍在后台渲染（stillRendering=true）不会跨号重复扣额，可传 conversation_id + download_existing=true（或 POST /v1/videos/fetch）零扣费继续等待/回捞成品。",
  },
];

/** 常见问题排查。 */
export const MCP_FAQ_DOC: readonly FaqItemDoc[] = [
  {
    question: "点击「一键安装」后，AI 客户端里还看不到 doubao_* 工具？",
    answer:
      "大多数桌面客户端只在启动或手动刷新时读取 MCP 配置。请按客户端提示刷新 MCP 列表或完全重启（macOS 用 ⌘Q 退出）；同时确认顶部环境检测中 Node.js 为 v22+。",
  },
  {
    question: "修改了网关端口后，需要重新安装 MCP 吗？",
    answer:
      "不需要。MCP 配置里只记录 DOUBAO_MEDIA_DATA_DIR，服务会自动热读取该目录下的 .env.local 端口配置。只有当应用移动位置导致 mcp_server.mjs 路径变化（状态显示「旧路径，可更新」）时，才需要点一次「更新路径」。",
  },
  {
    question: "一键安装会破坏我原本的其他 MCP 服务器配置吗？",
    answer:
      "不会。写入采用只改目标键的原子替换，并在首次改动前于同目录生成 <原文件名>.wishbox.backup 原始备份，绝不覆盖旧备份。如需还原，在 Finder 定位该文件覆盖回去即可。",
  },
  {
    question: "随心百宝关闭或网关未启动时，MCP 还能用吗？",
    answer:
      "可以。若开启了右上角「开机自启」，隔离工位与网关会通过 macOS LaunchAgent 后台常驻；即使网关停止，MCP Server 也会自动降级为进程内直连模式（local-sfx、方舟音频和已运行的 CDP 工位均可继续使用）。",
  },
  {
    question: "隔离浏览器工位会影响我平时用的 Chrome 或个人豆包 App 吗？",
    answer:
      "完全不会。工位使用独立的 chrome-profile 数据目录和独立 CDP 调试端口（默认 9226），与个人浏览器 Cookie、登录态和个人豆包进程彻底隔离；可在「服务概览」随时点击「自检」验证。",
  },
];
