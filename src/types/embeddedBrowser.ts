/** 全应用共用内置原生浏览器（Tauri WKWebView，0 MB 零 Dock 占用）前端契约与调用封装。 */

import { invoke } from "@tauri-apps/api/core";

export interface EmbeddedSessionInfo {
  id: string;
  label: string;
  title: string;
  url: string;
  visible: boolean;
  persistent: boolean;
  hideOnClose: boolean;
  cdpPort: number | null;
  userAgent: string;
}

export interface OpenEmbeddedBrowserInput {
  id: string;
  title?: string;
  url: string;
  width?: number;
  height?: number;
  visible?: boolean;
  persistent?: boolean;
  hideOnClose?: boolean;
  muteWhenHidden?: boolean;
  cdpPort?: number;
}

export async function listEmbeddedBrowsers(): Promise<EmbeddedSessionInfo[]> {
  return await invoke<EmbeddedSessionInfo[]>("embedded_browser_list");
}

export async function openEmbeddedBrowser(
  input: OpenEmbeddedBrowserInput,
): Promise<EmbeddedSessionInfo> {
  return await invoke<EmbeddedSessionInfo>("embedded_browser_open", { input });
}

export async function showEmbeddedBrowser(id: string): Promise<EmbeddedSessionInfo> {
  return await invoke<EmbeddedSessionInfo>("embedded_browser_show", { id });
}

export async function hideEmbeddedBrowser(id: string): Promise<EmbeddedSessionInfo> {
  return await invoke<EmbeddedSessionInfo>("embedded_browser_hide", { id });
}

export async function closeEmbeddedBrowser(id: string): Promise<boolean> {
  return await invoke<boolean>("embedded_browser_close", { id });
}
