<script setup lang="ts">
import {
  VuiButton as Button,
  VuiInput as Input,
  VuiSpace as Space,
  VuiTabPanel as TabPane,
  VuiTabs as Tabs,
  VuiTextarea as Textarea,
} from "vueui";
import { Alert, Drawer, Message } from "../shared/account-controls";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  CheckCircle2,
  Copy,
  Download,
  ExternalLink,
  FolderSync,
  KeyRound,
  LogIn,
} from "@lucide/vue";
import { onBeforeUnmount, ref, watch } from "vue";
import { useAntigravityStore } from "../../stores/antigravity";
import type { AntigravityOAuthSession } from "../../types/antigravity";
import { extractErrorMessage } from "./format";

const props = defineProps<{
  visible: boolean;
}>();

const emit = defineEmits<{
  "update:visible": [value: boolean];
}>();

const store = useAntigravityStore();

const activeTab = ref("oauth");

// ---------- OAuth 状态 ----------
const oauthSession = ref<AntigravityOAuthSession | null>(null);
const oauthLoading = ref(false);
const oauthCompleting = ref(false);
const oauthError = ref<string | null>(null);
const manualCallbackUrl = ref("");
let unlistenOAuth: UnlistenFn | null = null;
let oauthGen = 0;
let disposed = false;

// ---------- 批量导入状态 ----------
const bulkInput = ref("");
const bulkError = ref<string | null>(null);
const bulkLoading = ref(false);

async function teardownOAuthListener(): Promise<void> {
  if (unlistenOAuth) {
    unlistenOAuth();
    unlistenOAuth = null;
  }
}

async function resetOAuth(): Promise<void> {
  oauthGen += 1;
  await teardownOAuthListener();
  if (oauthSession.value) {
    void store.cancelOAuth().catch(() => {});
  }
  oauthSession.value = null;
  oauthError.value = null;
  manualCallbackUrl.value = "";
  oauthLoading.value = false;
  oauthCompleting.value = false;
}

async function handleStartOAuth(openBrowser = true): Promise<void> {
  const gen = ++oauthGen;
  oauthError.value = null;
  oauthLoading.value = true;
  try {
    await teardownOAuthListener();
    const session = await store.startOAuth(openBrowser);
    if (disposed || !props.visible || gen !== oauthGen) {
      // 仅在抽屉已关闭/卸载或当前无新一轮 OAuth 流程时取消后端会话，避免无参 cancel 误杀新会话
      if (disposed || !props.visible || (!oauthLoading.value && !oauthSession.value)) {
        void store.cancelOAuth().catch(() => {});
      }
      return;
    }
    oauthSession.value = session;

    const off = await listen<{ loginId?: string }>(
      "antigravity://oauth-callback-received",
      (event) => {
        if (!disposed && gen === oauthGen && event.payload?.loginId === session.loginId) {
          void handleCompleteOAuth(session.loginId, gen);
        }
      },
    );
    if (disposed || !props.visible || gen !== oauthGen) {
      off();
      return;
    }
    unlistenOAuth = off;

    // 启动后台等待完成
    void handleCompleteOAuth(session.loginId, gen);
  } catch (err) {
    if (!disposed && gen === oauthGen) {
      oauthError.value = extractErrorMessage(err);
    }
  } finally {
    if (!disposed && gen === oauthGen) {
      oauthLoading.value = false;
    }
  }
}

async function handleCompleteOAuth(loginId: string, gen = oauthGen): Promise<void> {
  if (
    disposed ||
    gen !== oauthGen ||
    oauthCompleting.value ||
    !oauthSession.value ||
    oauthSession.value.loginId !== loginId
  ) {
    return;
  }
  oauthCompleting.value = true;
  oauthError.value = null;
  try {
    const view = await store.completeOAuth(loginId);
    if (disposed || gen !== oauthGen) {
      return;
    }
    Message.success(`已添加账号：${view.email}`);
    await teardownOAuthListener();
    oauthSession.value = null;
    emit("update:visible", false);
  } catch (err) {
    if (disposed || gen !== oauthGen) {
      return;
    }
    const msg = extractErrorMessage(err);
    if (!msg.includes("取消")) {
      oauthError.value = msg;
    }
  } finally {
    if (!disposed && gen === oauthGen) {
      oauthCompleting.value = false;
    }
  }
}

async function handleSubmitManualCallback(): Promise<void> {
  if (!oauthSession.value) return;
  const raw = manualCallbackUrl.value.trim();
  if (!raw) {
    Message.warning("请粘贴浏览器回调地址");
    return;
  }
  oauthError.value = null;
  try {
    await store.submitOAuthCallback(oauthSession.value.loginId, raw);
    Message.info("已提交回调地址，正在换取凭据…");
  } catch (err) {
    oauthError.value = extractErrorMessage(err);
  }
}

async function copyAuthUrl(): Promise<void> {
  if (!oauthSession.value) return;
  try {
    await navigator.clipboard.writeText(oauthSession.value.authUrl);
    Message.success("已复制授权链接");
  } catch {
    Message.error("复制失败");
  }
}

async function openAuthUrlAgain(): Promise<void> {
  if (!oauthSession.value) return;
  try {
    await store.openExternalUrl(oauthSession.value.authUrl);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleBulkImport(): Promise<void> {
  bulkError.value = null;
  if (!bulkInput.value.trim()) {
    bulkError.value = "请输入 Refresh Token 或 JSON 内容";
    return;
  }
  bulkLoading.value = true;
  try {
    const res = await store.importTokensOrJson(bulkInput.value);
    if (res.failed.length === 0) {
      Message.success(`成功导入 ${res.imported.length} 个账号`);
      bulkInput.value = "";
      emit("update:visible", false);
    } else {
      Message.warning(
        `成功导入 ${res.imported.length} 个，失败 ${res.failed.length} 条`,
      );
      bulkError.value = res.failed.join("；");
    }
  } catch (err) {
    bulkError.value = extractErrorMessage(err);
  } finally {
    bulkLoading.value = false;
  }
}

async function handleImportCockpit(): Promise<void> {
  try {
    const res = await store.importFromCockpitTools();
    Message.success(`已从 Cockpit Tools 导入 ${res.imported.length} 个账号`);
    if (res.imported.length > 0) {
      emit("update:visible", false);
    }
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

async function handleImportLocal(): Promise<void> {
  try {
    const acc = await store.importLocalClient();
    Message.success(`已导入本机当前账号：${acc.email}`);
    emit("update:visible", false);
  } catch (err) {
    Message.error(extractErrorMessage(err));
  }
}

watch(
  () => props.visible,
  (open) => {
    if (!open) {
      void resetOAuth();
      bulkError.value = null;
    }
  },
);

onBeforeUnmount(() => {
  disposed = true;
  void resetOAuth();
});
</script>

<template>
  <Drawer
    :visible="visible"
    title="添加 Antigravity 账号"
    :width="'min(540px, 96vw)'"
    :footer="false"
    unmount-on-close
    @cancel="emit('update:visible', false)"
  >
    <div class="ag-drawer-body">
      <Tabs v-model:active-name="activeTab" type="tab" class="ag-drawer-tabs">
        <!-- Google OAuth 登录 -->
        <TabPane value="oauth" label="Google OAuth">
          <div class="ag-drawer-section">
            <p class="ag-drawer-desc">
              在浏览器完成 Google 授权后，账号会自动添加到随心百宝并拉取最新配额。
            </p>

            <Alert v-if="oauthError" type="error" closable @close="oauthError = null">
              {{ oauthError }}
            </Alert>

            <Space v-if="!oauthSession" wrap class="ag-drawer-actions">
              <Button
                type="primary"
                :loading="oauthLoading"
                @click="handleStartOAuth(true)"
              >
                <template #icon-before><LogIn :size="16" /></template>
                打开浏览器授权
              </Button>
              <Button
                variant="soft" tone="neutral"
                :loading="oauthLoading"
                @click="handleStartOAuth(false)"
              >
                仅生成授权链接
              </Button>
            </Space>

            <div v-else class="ag-oauth-pending">
              <div class="ag-oauth-pending__head">
                <CheckCircle2 :size="18" class="is-accent" />
                <div>
                  <strong>正在等待 Google 授权回调…</strong>
                  <p>在浏览器完成登录后，本窗口会自动保存账号并拉取实时配额。</p>
                </div>
              </div>

              <Space wrap class="ag-drawer-actions">
                <Button type="primary" size="small" @click="openAuthUrlAgain">
                  <template #icon-before><ExternalLink :size="13" /></template>
                  重新打开授权页
                </Button>
                <Button variant="soft" tone="neutral" size="small" @click="copyAuthUrl">
                  <template #icon-before><Copy :size="13" /></template>
                  复制授权链接
                </Button>
                <Button variant="text" tone="neutral" size="small" @click="resetOAuth">
                  取消
                </Button>
              </Space>

              <div class="ag-oauth-fallback">
                <label class="ag-field-label">
                  如浏览器未自动跳回，请粘贴地址栏的完整回调 URL：
                </label>
                <div class="ag-oauth-fallback__row">
                  <Input
                    v-model:value="manualCallbackUrl"
                    placeholder="http://localhost:xxxx/oauth-callback?code=..."
                  />
                  <Button variant="soft" tone="neutral" @click="handleSubmitManualCallback">
                    提交
                  </Button>
                </div>
              </div>
            </div>
          </div>
        </TabPane>

        <!-- Token / JSON 批量导入 -->
        <TabPane value="token" label="Token / JSON">
          <div class="ag-drawer-section">
            <p class="ag-drawer-desc">
              支持每行一个 <code>refresh_token</code>、<code>邮箱----密码----1//xxx</code> 分隔行，或导出格式的 JSON 对象 / 数组。
            </p>
            <Alert v-if="bulkError" type="error" closable @close="bulkError = null">
              {{ bulkError }}
            </Alert>
            <Textarea
              v-model:value="bulkInput"
              style="width: 100%; min-width: 0"
              placeholder='示例：&#10;1//0gxxxxxxxxxxxx&#10;或 JSON 数组：[{"refresh_token":"1//0g...","notes":"主力号","tags":["Pro"]}]'
            />
            <Button
              type="primary"
              :loading="bulkLoading"
              @click="handleBulkImport"
            >
              <template #icon-before><KeyRound :size="15" /></template>
              校验并导入账号
            </Button>
          </div>
        </TabPane>

        <!-- 本机与 Cockpit Tools 迁移 -->
        <TabPane value="migrate" label="一键迁移">
          <div class="ag-drawer-section">
            <div class="ag-migrate-card">
              <div class="ag-migrate-card__info">
                <strong>从 Cockpit Tools 只读同步</strong>
                <p>
                  <template v-if="store.importSources.cockpitToolsAvailable">
                    找到 {{ store.importSources.cockpitToolsAccountCount }} 个账号，不修改原数据。
                  </template>
                  <template v-else>
                    未找到可同步的账号。
                  </template>
                </p>
              </div>
              <div class="ag-migrate-card__action">
                <Button
                  type="primary"
                  :disabled="!store.importSources.cockpitToolsAvailable"
                  :loading="store.importing"
                  @click="handleImportCockpit"
                >
                  <template #icon-before><FolderSync :size="14" /></template>
                  立即同步
                </Button>
              </div>
            </div>

            <div class="ag-migrate-card">
              <div class="ag-migrate-card__info">
                <strong>导入本机客户端登录</strong>
                <p>导入当前登录的账号，不切换客户端账号。</p>
              </div>
              <div class="ag-migrate-card__action">
                <Button
                  variant="soft" tone="neutral"
                  :loading="store.importing"
                  @click="handleImportLocal"
                >
                  <template #icon-before><Download :size="14" /></template>
                  读取导入
                </Button>
              </div>
            </div>
          </div>
        </TabPane>
      </Tabs>
    </div>
  </Drawer>
</template>
