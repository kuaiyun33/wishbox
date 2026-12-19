import { Fingerprint, KeyRound, Languages, NotebookText, Server } from "@lucide/vue";
import type { Component } from "vue";
import browserGlyph from "../../assets/sidebar/browser.svg?url";
import doubaoGlyph from "../../assets/sidebar/doubao.svg?url";
import geminiGlyph from "../../assets/sidebar/gemini.svg?url";
import transferGlyph from "../../assets/sidebar/file-transfer.svg?url";
import openAiGlyph from "../../assets/sidebar/openai.svg?url";

interface SidebarTool {
  readonly title: string;
  readonly icon: Component | string;
  readonly path: string;
  readonly dividerBefore?: boolean;
}

export const capturePath = "/snaptrans";
export const nearbyPath = "/nearby";
export const memoPath = "/memo";
export const browserPath = "/browser";
export const accountsPath = "/accounts";
export const codexServicePath = "/codex-service";
export const autoLoginPath = "/auto-login";
export const antigravityPath = "/antigravity";
export const doubaoMediaPath = "/doubao-media";
export const doubaoPojiaPath = "/doubao-pojia";
export const twofaPath = "/twofa";

/** 主窗口支持的工具入口。 */
export const tools: readonly SidebarTool[] = [
  { title: "局域网传输", icon: transferGlyph, path: nearbyPath },
  { title: "备忘录", icon: NotebookText, path: memoPath },
  { title: "Codex 账号", icon: openAiGlyph, path: accountsPath, dividerBefore: true },
  { title: "Codex 服务", icon: Server, path: codexServicePath },
  { title: "Codex 登录", icon: KeyRound, path: autoLoginPath },
  { title: "Antigravity", icon: geminiGlyph, path: antigravityPath, dividerBefore: true },
  { title: "豆包媒体网关", icon: doubaoGlyph, path: doubaoMediaPath },
  { title: "豆包破甲", icon: doubaoGlyph, path: doubaoPojiaPath },
  { title: "截图翻译", icon: Languages, path: capturePath, dividerBefore: true },
  { title: "2FA 验证", icon: Fingerprint, path: twofaPath },
  { title: "默认浏览器", icon: browserGlyph, path: browserPath },
];
