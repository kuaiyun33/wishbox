import { Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { onScopeDispose, ref, type Ref } from "vue";
import type { AuthImportResult } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";

/** 文件和粘贴 JSON 共用后端校验；关闭抽屉时清除凭据草稿。 */
export function useAccountJsonImport(
  controller: AccountsController,
  alias: Ref<string>,
  joinApi: Ref<boolean>,
  done: () => void,
) {
  const text = ref("");
  const fileName = ref("");
  const reading = ref(false);
  const fileInput = ref<HTMLInputElement>();
  let disposed = false;

  /** 使用用户选择的 File 读取内容，不授予任意文件系统读取权限。 */
  async function loadFile(event: Event): Promise<void> {
    const input = event.target as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file || reading.value) return;
    reading.value = true;
    try {
      if (file.size > 10 * 1024 * 1024) throw new Error("账号 JSON 不能超过 10 MB");
      const content = await file.text();
      if (!disposed) {
        text.value = content;
        fileName.value = file.name;
      }
    } catch (error) {
      if (!disposed) Message.error(error instanceof Error ? error.message : "文件读取失败");
    } finally {
      if (!disposed) reading.value = false;
    }
  }

  /** 成功后显示新增/更新数量；出错时保留输入，便于修正整批数据。 */
  async function importJson(): Promise<void> {
    const result = await controller.execute(async () => {
      const before = controller.snapshotProfileVersions();
      const imported = await invoke<AuthImportResult>("accounts_add_auth_json_profile", {
        alias: alias.value.trim() || null,
        authJson: text.value,
      });
      await controller.reload();
      const joinedCount = joinApi.value ? await controller.appendImportedToApiPool(before) : 0;
      return { imported, joinedCount };
    });
    if (result && !disposed) {
      text.value = "";
      const apiNote = result.joinedCount > 0 ? `，已自动加入 API 账号池 ${result.joinedCount} 个` : "";
      Message.success(`导入完成：新增 ${result.imported.added} 个，更新 ${result.imported.updated} 个账号${apiNote}`);
      done();
    }
  }

  onScopeDispose(() => { disposed = true; text.value = ""; fileName.value = ""; });
  return { text, fileName, reading, fileInput, loadFile, importJson };
}
