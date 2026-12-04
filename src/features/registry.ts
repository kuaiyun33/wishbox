import { Fingerprint, Languages } from "@lucide/vue";
import type { Component } from "vue";
import browserGlyph from "../../assets/sidebar/browser.svg?url";
import geminiGlyph from "../../assets/sidebar/gemini.svg?url";
import openAiGlyph from "../../assets/sidebar/openai.svg?url";

interface SidebarTool {
  readonly title: string;
  readonly icon: Component | string;
  readonly path: string;
}

export const capturePath = "/snaptrans";
export const browserPath = "/browser";
export const accountsPath = "/accounts";
export const antigravityPath = "/antigravity";
export const twofaPath = "/twofa";

/** 主窗口支持的工具入口。 */
export const tools: readonly SidebarTool[] = [
  { title: "截图翻译", icon: Languages, path: capturePath },
  { title: "默认浏览器", icon: browserGlyph, path: browserPath },
  { title: "Codex 账号", icon: openAiGlyph, path: accountsPath },
  { title: "Antigravity", icon: geminiGlyph, path: antigravityPath },
  { title: "2FA 验证", icon: Fingerprint, path: twofaPath },
];
