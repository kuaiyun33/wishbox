import type { SnaptransSettings } from "../../types/settings";

/** 设置页分组组件共用的入参 */
export interface SettingsGroupProps {
  /** 后端读回的截图翻译设置 */
  settings: SnaptransSettings;
  /** 正在写入的字段，写入期间各控件都禁用，防止两次整份写入互相覆盖 */
  pending: keyof SnaptransSettings | null;
  /** 每次写入结束（成功或失败）加一，草稿控件据此回到读回值 */
  revision: number;
}
