/**
 * 设置的数据结构，照 docs/specs/settings.md §4.2（规格提交 a7a5a12）原样写
 *
 * 注：已逐字段对齐后端 feat/settings-general-backend 52f1120 的 src-tauri/src/settings/mod.rs（getTextType 对齐 ba1a9f1）
 * （serde rename_all = "camelCase"，没有 skip_serializing_if，Option<T> ↔ T | null）；
 * HotkeyStatus 对齐 src-tauri/src/snaptrans/mod.rs L219–228
 */
import type { GetTextType, HotkeyStatus } from "./snaptrans";

export type ViewMode = "contrast" | "original" | "translated";
export type CopyMode = "none" | "translation" | "original" | "contrast";
export type HotkeySlot = "capture" | "recapture" | "clipboard" | "toggleResult";

export interface GeneralSettings {
  hideDock: boolean;
  /** 显示菜单栏图标，默认开启。暂定字段名，等后端契约核对 */
  showMenuBarIcon: boolean;
  hideDockOnClose: boolean;
  hideDockOnLogin: boolean;
  showHomeOnLaunch: boolean;
}

export interface SettingsFile {
  version: number;
  general: GeneralSettings;
}

export interface SnaptransSettings {
  version: number;
  captureAccelerator: string | null;
  recaptureAccelerator: string | null;
  clipboardAccelerator: string | null;
  toggleResultAccelerator: string | null;
  fromLang: string;
  toLang: string;
  viewMode: ViewMode;
  copyMode: CopyMode;
  /** 后端 ba1a9f1 mod.rs L123–130 的 GetTextType（camelCase，默认 contrast），取值和 types/snaptrans.ts 的 GetTextType 完全一致，直接复用 */
  getTextType: GetTextType;
  playSound: boolean;
  autoSpeak: boolean;
  pinByDefault: boolean;
  autoClose: boolean;
  autoCloseSec: number;
  ocrAccurate: boolean;
  showBoxes: boolean;
  mergeLines: boolean;
  keepLineBreaks: boolean;
  overlayAlpha: number;
}

/** 登录项状态，取值见后端 settings/login_item.rs L12–20（macOS）、L88（其他平台） */
export type LoginItemState = "notRegistered" | "enabled" | "requiresApproval" | "notFound" | "unknown";

export interface LoginItemStatus {
  /** status == enabled */
  enabled: boolean;
  status: LoginItemState;
  error: string | null;
}

export interface HotkeyStatusSet {
  capture: HotkeyStatus;
  recapture: HotkeyStatus;
  clipboard: HotkeyStatus;
  toggleResult: HotkeyStatus;
}

/** 启动方式判定依据，取值见后端 settings/launch.rs L23、L34、L38、L42、L51 */
export type LaunchEvidence = "appleEvent:lgit" | "appleEvent:lgitFalse" | "appleEvent:noLgit" | "none";

export interface LaunchContext {
  launchedAtLogin: boolean;
  evidence: LaunchEvidence;
}

/** NSApplication.activationPolicy 读回，取值见后端 settings/dock.rs L12、L55–61、L67 */
export type ActivationPolicy = "regular" | "accessory" | "prohibited" | "unknown";

export interface SettingsSnapshot {
  general: GeneralSettings;
  snaptrans: SnaptransSettings;
  loginItem: LoginItemStatus;
  hotkeys: HotkeyStatusSet;
  launch: LaunchContext;
  activationPolicy: ActivationPolicy;
  warnings: string[];
}

/** settings://open 的 payload，后端 mod.rs L293–298 只放行这两个值，L309 原样发出 */
export type SettingsOpenPage = "general" | "snaptrans";
