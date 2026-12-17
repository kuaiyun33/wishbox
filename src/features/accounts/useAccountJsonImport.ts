import { Message } from "../shared/account-controls";
import { invoke } from "@tauri-apps/api/core";
import { computed, onScopeDispose, ref, type Ref } from "vue";
import type { AuthImportResult } from "../../types/accounts";
import type { AccountsController } from "./useAccounts";

/** 整批账号 JSON 的字节上限，与后端校验一致 */
const MAX_IMPORT_BYTES = 10 * 1024 * 1024;

/**
 * 管理本次导入的 JSON 草稿
 *
 * 注：单文件与粘贴共用编辑器，多文件按选择顺序一次提交
 *
 * @param controller 账号页控制器
 * @param alias 单账号别名
 * @param joinApi 是否将导入的账号加入 API 账号池
 * @param done 导入成功回调
 * @returns 编辑器状态、文件选择和导入操作
 */
export function useAccountJsonImport(
  controller: AccountsController,
  alias: Ref<string>,
  joinApi: Ref<boolean>,
  done: () => void,
) {
  /** 草稿只保留在抽屉内，每份草稿独立管理编辑器撤销历史 */
  const drafts = ref([{ key: Symbol(), name: "", text: "" }]);
  /** 当前编辑的文件序号，选择器使用字符串值 */
  const selected = ref("0");
  const current = computed(() => drafts.value[Number(selected.value)]);
  const fileOptions = computed(() => drafts.value.map(({ name }, index) => ({
    value: String(index),
    label: `${index + 1}. ${name}`,
    title: name,
  })));
  const multiple = computed(() => drafts.value.length > 1);
  /** 是否正在读取本次选择的文件 */
  const reading = ref(false);
  const fileInput = ref<HTMLInputElement>();
  let disposed = false;

  /** 整批读取成功后再替换草稿，取消选择或读取失败保留原输入 */
  async function loadFiles(event: Event): Promise<void> {
    const input = event.target as HTMLInputElement;
    const files = Array.from(input.files ?? []);
    input.value = "";
    if (!files.length || reading.value || controller.busy) return;
    if (files.reduce((sum, file) => sum + file.size, 0) > MAX_IMPORT_BYTES) {
      Message.error("账号 JSON 合计不能超过 10 MB");
      return;
    }
    reading.value = true;
    const next = [];
    try {
      for (const file of files) {
        const text = await file.text();
        if (disposed) return;
        next.push({ key: Symbol(), name: file.name, text });
      }
      selected.value = "0";
      drafts.value = next;
    } catch {
      if (!disposed) Message.error(`第 ${next.length + 1} 个文件读取失败，请重新选择`);
    } finally {
      if (!disposed) reading.value = false;
    }
  }

  function removeFile(): void {
    const index = Number(selected.value);
    if (multiple.value) {
      drafts.value.splice(index, 1);
      selected.value = String(Math.min(index, drafts.value.length - 1));
    } else {
      drafts.value = [{ key: Symbol(), name: "", text: "" }];
    }
  }

  /** 后端一次校验和写入全部文档，失败时保留各文件的编辑内容 */
  async function importJson(): Promise<void> {
    if (reading.value) return;
    const result = await controller.execute(async () => {
      const before = controller.snapshotProfileVersions();
      const imported = await invoke<AuthImportResult>("accounts_add_auth_json_profile", {
        alias: multiple.value ? null : alias.value.trim() || null,
        documents: drafts.value.map(({ text }) => text),
      });
      await controller.reload();
      const joinedCount = joinApi.value ? await controller.appendImportedToApiPool(before) : 0;
      return { imported, joinedCount };
    });
    if (result && !disposed) {
      const apiNote = result.joinedCount > 0 ? `，已自动加入 API 账号池 ${result.joinedCount} 个` : "";
      Message.success(`导入完成，新增 ${result.imported.added} 个，更新 ${result.imported.updated} 个账号${apiNote}`);
      done();
    }
  }

  onScopeDispose(() => { disposed = true; drafts.value = []; });
  return { current, selected, fileOptions, multiple, reading, fileInput, loadFiles, removeFile, importJson };
}
